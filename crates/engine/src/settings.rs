//! What the engine is told from outside: the environment and the site, both read once at the start.

use std::{
    env,
    fmt::Display,
    fs::File,
    io::{self, Read},
    iter,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    ops::RangeInclusive,
    os::fd::AsFd,
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

use link::{Broken, Site};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use socket2::SockRef;
use sound::Sound;
use thiserror::Error;
use tracing::warn;
use tracing_subscriber::filter::{LevelFilter, Targets};
use types::{Lane, Net, Private, limits, may_be_named};

use crate::{complaints::Discreet, kept::Id, link::IS_A_REST};

const SITE_FILE: &str = "RUSTERISK_SITE_FILE";
const ADDRESS: &str = "RUSTERISK_ADDRESS";
const LISTEN: &str = "RUSTERISK_LISTEN";
const LOCAL_NETS: &str = "RUSTERISK_LOCAL_NETS";
const EXTERNAL_ADDRESS: &str = "RUSTERISK_EXTERNAL_ADDRESS";
const PLACE: &str = "RUSTERISK_PLACE";
const EMERGENCY_WITHOUT_SIGN_IN: &str = "RUSTERISK_EMERGENCY_WITHOUT_SIGN_IN";
const MOST_MINUTES: &str = "RUSTERISK_MOST_MINUTES_A_DAY";
const MOST_OVERSEAS_MINUTES: &str = "RUSTERISK_MOST_OVERSEAS_MINUTES_A_DAY";
const MACHINE: &str = "RUSTERISK_MACHINE";
const VOICEMAIL_MB: &str = "RUSTERISK_VOICEMAIL_MB";
const LOG: &str = "RUSTERISK_LOG";
// Only for tests.
const PHONE_PORT: &str = "RUSTERISK_TEST_PHONE_PORT";
const LINE_PORTS: &str = "RUSTERISK_TEST_LINE_PORTS";
const SOUND_PORTS: &str = "RUSTERISK_TEST_SOUND_PORTS";
const APP_SOUND_PORT: &str = "RUSTERISK_TEST_APP_SOUND_PORT";
const SOCKET: &str = "RUSTERISK_TEST_SOCKET";
const APPS_SOCKET: &str = "RUSTERISK_TEST_APPS_SOCKET";
const DATA: &str = "RUSTERISK_TEST_DATA";
const VOICEMAIL: &str = "RUSTERISK_TEST_VOICEMAIL";
const RING_SECONDS: &str = "RUSTERISK_TEST_RING_SECONDS";
const MAX_CALL_SECONDS: &str = "RUSTERISK_TEST_MAX_CALL_SECONDS";
const SENTENCE: &str = "RUSTERISK_TEST_SENTENCE";
const FOR_TESTS: [&str; 11] = [
    PHONE_PORT,
    LINE_PORTS,
    SOUND_PORTS,
    APP_SOUND_PORT,
    SOCKET,
    APPS_SOCKET,
    DATA,
    VOICEMAIL,
    RING_SECONDS,
    MAX_CALL_SECONDS,
    SENTENCE,
];

/// Where the server connects. The folder belongs to the engine, and the server can only read it.
const SERVER_SOCKET: &str = "/run/engine/engine.sock";
/// Where the front brings apps and pages. It has a folder of its own, so that the front does not see
/// the other one.
const FRONT_SOCKET: &str = "/run/apps/ws.sock";
/// What the engine keeps for its next start.
const DATA_FOLDER: &str = "/var/lib/engine";
/// Where the messages are that callers leave. The server reads them there.
const VOICEMAIL_FOLDER: &str = "/voicemail";
/// The server counts in the same ones.

/// Where phones may be in an office, unless the settings say something else: all private ranges,
/// because phones often have a network of their own.
const PRIVATE: [(Ipv4Addr, u8); 3] = [
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
];
/// Not public either: what some VPNs use, this machine, and what a machine gives itself.
const OTHERS_INSIDE: [(Ipv4Addr, u8); 3] = [
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
];

const HAS_THIS_MACHINE: &str = "RUSTERISK_LOCAL_NETS has the address of this machine. In a data \
     centre, it should name only networks with desk phones in them, such as those behind a VPN.";
const HAS_A_PUBLIC_ONE: &str = "RUSTERISK_LOCAL_NETS has a public network. Calls from there cross \
     the internet in the clear, and whoever comes from there counts as a desk phone. Put these \
     phones behind a VPN.";
/// One warning, because the server takes only so many.
const HAS_BOTH: &str = "RUSTERISK_LOCAL_NETS has the address of this machine and a public network. \
     Whoever comes from there counts as a desk phone, and its calls are in the clear. Name only \
     networks behind a VPN.";

/// Why the engine cannot start, for the person who has to do something about it.
#[derive(Debug, Error)]
pub enum StartError {
    #[error("{name}: {reason}")]
    Setting { name: &'static str, reason: String },
    #[error(
        "this machine has no way to other networks, so its address is not known. Connect it, or \
         set {ADDRESS} to the address that phones use"
    )]
    NoAddress,
    #[error("the site in {} cannot be read: {reason}", .file.display())]
    Site { file: PathBuf, reason: String },
    #[error("the site in {} breaks these rules:{}", .file.display(), rows(.broken))]
    BrokenSite { file: PathBuf, broken: Vec<Broken> },
    #[error("UDP port {} on {} cannot be opened: {error}{}", .at.port(), .at.ip(), advice(.error))]
    Port { at: SocketAddr, error: io::Error },
    #[error(
        "another engine uses {} already. Stop that one first, or give this one a volume of its own",
        .0.display()
    )]
    InUse(PathBuf),
    #[error("the system does not give what is needed: {0}")]
    System(io::Error),
}

impl StartError {
    /// Whether it is only too early. After a power cut, the network can come up after the engine.
    pub fn may_pass(&self) -> bool {
        match self {
            Self::NoAddress => true,
            Self::Port { error, .. } => error.kind() == io::ErrorKind::AddrNotAvailable,
            _ => false,
        }
    }

    /// Whether somebody else has a port, perhaps only for a moment.
    pub fn is_taken(&self) -> bool {
        matches!(self, Self::Port { error, .. } if error.kind() == io::ErrorKind::AddrInUse)
    }
}

fn rows(broken: &[Broken]) -> String {
    let told = broken.iter().take(limits::BROKEN_ROWS_TOLD);
    let told = told.map(|Broken { row, rule }| format!("\n  {}: {rule}", Discreet(row)));
    let more = broken.len().saturating_sub(limits::BROKEN_ROWS_TOLD);
    let more = (more > 0).then(|| format!("\n  and {more} more"));
    told.chain(more).collect()
}

fn advice(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::AddrInUse => ". Another program uses it, or another engine".into(),
        io::ErrorKind::AddrNotAvailable => {
            format!(". This machine does not have that address. Check {ADDRESS} and {LISTEN}")
        }
        io::ErrorKind::PermissionDenied => ". The engine is not allowed to".into(),
        _ => String::new(),
    }
}

/// Where this machine is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Office,
    /// In a data centre, where the network around it is not one for desk phones.
    Cloud,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// `None`: the server brings the site.
    pub site_file: Option<PathBuf>,
    /// The address that is written into messages. `None`: the one of the default route.
    pub address: Option<Ipv4Addr>,
    /// The address to open ports on. `None`: the same.
    pub listen: Option<Ipv4Addr>,
    /// Where others reach this machine from outside. `None`: at the same address as phones.
    pub external: Option<Ipv4Addr>,
    pub place: Place,
    /// Where desk phones may be.
    pub local: Vec<Net>,
    pub emergency_without_sign_in: bool,
    /// Somebody has said that this machine is no copy of another one. It counts only on the machine
    /// with this ID.
    pub machine: Option<Id>,
    /// What goes into the log.
    pub log: Targets,
    pub phone_port: u16,
    /// One for each line that there can be. `None`: they stay shut.
    pub line_ports: Option<RangeInclusive<u16>>,
    pub sound_ports: RangeInclusive<u16>,
    /// For the sound of all apps and pages.
    pub app_sound_port: u16,
    pub socket: PathBuf,
    pub apps_socket: PathBuf,
    pub data: PathBuf,
    pub voicemail: PathBuf,
    /// So much may all messages take together.
    pub voicemail_bytes: u64,
    pub calls: calls::Settings,
    /// Which of the limits for minutes are no whole number, so that they count as 0. The engine
    /// runs all the same, because without it nobody can call for help.
    pub no_numbers: Vec<&'static str>,
    /// Whether whoever calls for help in vain hears notes, as long as there is no recording of the
    /// sentence. For trying real phones, see `has_sentence` in `main.rs`.
    pub wants_notes: bool,
    /// Which of the settings are set that only tests need.
    pub for_tests: Vec<&'static str>,
}

impl Settings {
    pub fn from_env() -> Result<Self, StartError> {
        Self::from_lookup(|name| match env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(env::VarError::NotPresent) => Ok(None),
            Err(env::VarError::NotUnicode(_)) => Err(wrong(name, "is not UTF-8")),
        })
    }

    /// An empty variable counts as not set, which is how Compose passes an unset one. Only for the
    /// site that is a mistake, because an office without phones would look as if it was meant.
    fn from_lookup(
        lookup: impl Fn(&'static str) -> Result<Option<String>, StartError>,
    ) -> Result<Self, StartError> {
        let get = |name| Ok(lookup(name)?.filter(|value| !value.is_empty()));
        let site_file = lookup(SITE_FILE)?;
        if site_file.as_ref().is_some_and(String::is_empty) {
            let reason = "has to name the file with the extensions, or must not be there at all";
            return Err(wrong(SITE_FILE, reason));
        }
        let mut settings = Self {
            site_file: site_file.map(PathBuf::from),
            address: None,
            listen: None,
            external: None,
            place: Place::Office,
            local: PRIVATE.map(|(address, bits)| net(address, bits)).into(),
            emergency_without_sign_in: true,
            machine: None,
            log: Targets::new().with_default(LevelFilter::INFO),
            phone_port: limits::PHONE_PORT,
            line_ports: Some(limits::TRUNK_PORTS),
            sound_ports: limits::SOUND_PORTS,
            app_sound_port: limits::APP_SOUND_PORT,
            socket: SERVER_SOCKET.into(),
            apps_socket: FRONT_SOCKET.into(),
            data: DATA_FOLDER.into(),
            voicemail: VOICEMAIL_FOLDER.into(),
            voicemail_bytes: limits::VOICEMAIL_BYTES,
            calls: calls::Settings::default(),
            no_numbers: Vec::new(),
            wants_notes: false,
            for_tests: Vec::new(),
        };
        if let Some(value) = get(ADDRESS)? {
            settings.address = Some(phone_address(&value)?);
        }
        if let Some(value) = get(LISTEN)? {
            settings.listen = Some(parse(LISTEN, &value, "an IPv4 address")?);
        }
        if let Some(value) = get(EXTERNAL_ADDRESS)? {
            settings.external = Some(external_address(&value)?);
        }
        if let Some(value) = get(PLACE)? {
            settings.place = match value.as_str() {
                "office" => Place::Office,
                "cloud" => Place::Cloud,
                _ => return Err(wrong(PLACE, "has to be office or cloud")),
            };
        }
        if settings.place == Place::Cloud {
            settings.local = Vec::new();
        }
        if let Some(value) = get(LOCAL_NETS)? {
            settings.local = local_nets(&value)?;
        }
        if let Some(value) = get(EMERGENCY_WITHOUT_SIGN_IN)? {
            settings.emergency_without_sign_in = match value.as_str() {
                "yes" => true,
                "no" => false,
                _ => return Err(wrong(EMERGENCY_WITHOUT_SIGN_IN, "has to be yes or no")),
            };
        }
        for (name, most) in [
            (MOST_MINUTES, &mut settings.calls.most_minutes),
            (
                MOST_OVERSEAS_MINUTES,
                &mut settings.calls.most_overseas_minutes,
            ),
        ] {
            let number = get(name).map(|value| value.map(|value| value.parse().ok()));
            match number {
                Ok(None) => {}
                Ok(Some(Some(number))) => *most = number,
                Ok(Some(None)) | Err(_) => settings.no_numbers.push(name),
            }
        }
        // Of one that makes no sense, the server says so on its pages, and both use the usual one.
        let megabytes = get(VOICEMAIL_MB)?.and_then(|value| value.parse::<u32>().ok());
        let megabytes = megabytes.filter(|it| limits::VOICEMAIL_UNITS.contains(it));
        if let Some(megabytes) = megabytes {
            settings.voicemail_bytes = u64::from(megabytes) * limits::VOICEMAIL_UNIT;
        }
        if let Some(value) = get(MACHINE)? {
            let id = Id::parse(&value);
            let what = "has to be the ID that is in /run/rusterisk/machine";
            settings.machine = Some(id.ok_or_else(|| wrong(MACHINE, what))?);
        }
        if let Some(value) = get(LOG)? {
            settings.log = log_filter(&value)?;
        }
        if let Some(value) = get(PHONE_PORT)? {
            let port: u16 = parse(PHONE_PORT, &value, "a port")?;
            settings.phone_port = port;
        }
        if let Some(value) = get(LINE_PORTS)? {
            settings.line_ports = Some(line_ports(&value)?);
        }
        if let Some(value) = get(SOUND_PORTS)? {
            settings.sound_ports = sound_ports(&value)?;
        }
        if let Some(value) = get(APP_SOUND_PORT)? {
            settings.app_sound_port = parse(APP_SOUND_PORT, &value, "a port")?;
        }
        if let Some(value) = get(SOCKET)? {
            settings.socket = value.into();
        }
        if let Some(value) = get(APPS_SOCKET)? {
            settings.apps_socket = value.into();
        }
        if let Some(value) = get(DATA)? {
            settings.data = value.into();
        }
        if let Some(value) = get(VOICEMAIL)? {
            settings.voicemail = value.into();
        }
        if let Some(value) = get(RING_SECONDS)? {
            settings.calls.ring = Some(seconds(RING_SECONDS, &value)?);
        }
        if let Some(value) = get(MAX_CALL_SECONDS)? {
            settings.calls.longest_call = seconds(MAX_CALL_SECONDS, &value)?;
        }
        if let Some(value) = get(SENTENCE)? {
            if value != "notes" {
                return Err(wrong(SENTENCE, "has to be notes"));
            }
            settings.wants_notes = true;
        }
        for name in FOR_TESTS {
            settings.for_tests.extend(get(name)?.map(|_| name));
        }
        Ok(settings)
    }

    /// A call that ends after a minute is hard to explain otherwise, and so is one that finds no
    /// port.
    pub fn warning(&self) -> Option<Box<str>> {
        let has_other_ports = self.for_tests.contains(&SOUND_PORTS);
        let ports = has_other_ports.then(|| format!(", with ports for {}", self.room()));
        let ports = ports.unwrap_or_default();
        let start = format!("Settings are used that are only for tests{ports}, and an office");
        let names = self.for_tests.join(", ");
        (!names.is_empty()).then(|| format!("{start} must not have them: {names}").into())
    }

    /// What is wrong with the limits for minutes.
    pub fn about_numbers(&self) -> impl Iterator<Item = Box<str>> {
        let names = self.no_numbers.iter();
        names.map(|name| format!("{name} is no whole number of minutes, so it counts as 0.").into())
    }

    /// One for each leg. The port after it is for its reports.
    pub fn ports_of_legs(&self) -> Vec<u16> {
        self.sound_ports.clone().step_by(2).collect()
    }

    /// How many legs can be open at once, for the log and for the status.
    pub fn room(&self) -> String {
        let ports = self.ports_of_legs();
        let lanes = [Lane::Ordinary, Lane::Emergency];
        let [ordinary, emergency] = lanes.map(|lane| Sound::room(&ports, lane));
        if ordinary == ports.len() {
            // Only tests have so few that nothing is kept for 000.
            return format!("{ordinary} legs in all");
        }
        format!("{ordinary} ordinary legs and {emergency} about 000")
    }

    /// Lines outside are told an address that is not one on the internet. `office` is the one of the
    /// phones.
    pub fn is_hidden(&self, office: IpAddr) -> bool {
        let told = self.external.map_or(office, IpAddr::from);
        !may_be_named(told, &[], &[], Private::Refused)
    }

    /// No desk phone can be in one of the local networks. While the engine opens only IPv4 ports,
    /// none calls from an IPv6 one.
    pub fn is_shut(&self) -> bool {
        !self.local.iter().any(|net| net.address.is_ipv4())
    }

    /// The same for the local networks, once the office address is known. `route` is the address of
    /// the default route, if there is one.
    pub fn warning_at(&self, office: IpAddr, route: Option<Ipv4Addr>) -> Option<&'static str> {
        let others = self.listen.into_iter().chain(route);
        let mut own = iter::once(office).chain(others.map(IpAddr::V4));
        let is_local = |ip| self.local.iter().any(|net| net.contains(ip));
        // In an office, a list of its networks always has this machine.
        let has_this_machine = self.place == Place::Cloud && own.any(is_local);
        match (has_this_machine, self.local.iter().any(is_public)) {
            (true, true) => Some(HAS_BOTH),
            (true, false) => Some(HAS_THIS_MACHINE),
            (false, true) => Some(HAS_A_PUBLIC_ONE),
            (false, false) => None,
        }
    }
}

fn wrong(name: &'static str, reason: impl Display) -> StartError {
    let reason = reason.to_string();
    StartError::Setting { name, reason }
}

fn parse<T: FromStr>(name: &'static str, value: &str, what: &str) -> Result<T, StartError> {
    let error = |_| wrong(name, format_args!("has to be {what}, not {value:?}"));
    value.parse().map_err(error)
}

fn seconds(name: &'static str, value: &str) -> Result<Duration, StartError> {
    let seconds: u32 = parse(name, value, "a whole number of seconds")?;
    Ok(Duration::from_secs(seconds.into()))
}

fn phone_address(value: &str) -> Result<Ipv4Addr, StartError> {
    let address: Ipv4Addr = parse(ADDRESS, value, "an IPv4 address")?;
    if address.is_unspecified() || address.is_multicast() || address.is_broadcast() {
        let reason = format_args!("has to be the address of this machine, not {address}");
        return Err(wrong(ADDRESS, reason));
    }
    Ok(address)
}

/// A private one can be right, because a provider can be reached through a network of its own. A name
/// is not looked up yet.
fn external_address(value: &str) -> Result<Ipv4Addr, StartError> {
    let address: Ipv4Addr = parse(EXTERNAL_ADDRESS, value, "an IPv4 address")?;
    if !may_be_named(address.into(), &[], &[], Private::Allowed) {
        let reason = format_args!("has to be where others reach this machine, not {address}");
        return Err(wrong(EXTERNAL_ADDRESS, reason));
    }
    Ok(address)
}

fn net(address: Ipv4Addr, bits: u8) -> Net {
    Net {
        address: address.into(),
        bits,
    }
}

/// Also if only a part of it is. While the engine opens only IPv4 ports, no call comes from an IPv6
/// network. Whoever opens others has to say here which of those are public.
fn is_public(local: &Net) -> bool {
    let mut inside = PRIVATE.iter().chain(&OTHERS_INSIDE);
    let is_inside = inside
        .any(|(address, bits)| *bits <= local.bits && net(*address, *bits).contains(local.address));
    local.address.is_ipv4() && !is_inside
}

fn local_nets(value: &str) -> Result<Vec<Net>, StartError> {
    let what = "networks with commas between them, such as 192.168.1.0/24";
    let nets = value.split(',').map(|net| {
        let net: Net = parse(LOCAL_NETS, net.trim(), what)?;
        let least = types::limits::LOCAL_NETWORK_BITS;
        if net.bits < least {
            let reason = format!("has to be networks of /{least} or smaller");
            return Err(wrong(LOCAL_NETS, reason));
        }
        // No phone would be in it, because its length is not the one of an IPv4 network.
        if net.address.is_ipv6() && net.address.to_canonical().is_ipv4() {
            let what = "has to have IPv4 networks in their usual form, such as 192.168.1.0/24";
            return Err(wrong(LOCAL_NETS, format_args!("{what}, not {net}")));
        }
        Ok(net)
    });
    nets.collect()
}

fn log_filter(value: &str) -> Result<Targets, StartError> {
    // Alone, a word that is no level names a part of the program, and silences all others.
    let is_clear = |part: &str| part.contains('=') || part.parse::<LevelFilter>().is_ok();
    let what = "a level such as info, or a list such as info,sip=debug";
    if value.split(',').all(is_clear) {
        parse(LOG, value, what)
    } else {
        Err(wrong(LOG, format_args!("has to be {what}, not {value:?}")))
    }
}

fn line_ports(value: &str) -> Result<RangeInclusive<u16>, StartError> {
    let range = value.split_once('-').and_then(|(first, last)| {
        let range: RangeInclusive<u16> = first.parse().ok()?..=last.parse().ok()?;
        (*range.start() > 0 && (1..=limits::TRUNKS).contains(&range.len())).then_some(range)
    });
    let what = "at most 20 ports, such as 5062-5081";
    range.ok_or_else(|| wrong(LINE_PORTS, format_args!("has to be {what}, not {value:?}")))
}

/// Each leg needs an even port and the one after it.
fn sound_ports(value: &str) -> Result<RangeInclusive<u16>, StartError> {
    let range = value.split_once('-').and_then(|(first, last)| {
        let (first, last): (u16, u16) = (first.parse().ok()?, last.parse().ok()?);
        (first > 0 && first < last && first.is_multiple_of(2) && last % 2 == 1)
            .then_some(first..=last)
    });
    let what = "an even port and a later odd one, such as 10000-10039";
    range.ok_or_else(|| wrong(SOUND_PORTS, format_args!("has to be {what}, not {value:?}")))
}

/// Reads the site and checks it. Nothing of the file is quoted, except names of fields.
pub fn read_site(file: &Path) -> Result<Site, StartError> {
    let cannot = |reason: String| StartError::Site {
        file: file.into(),
        reason,
    };
    let mut json = Vec::new();
    let most = u64::try_from(limits::APPLY_BYTES).unwrap_or(u64::MAX);
    File::open(file)
        .and_then(|opened| opened.take(most.saturating_add(1)).read_to_end(&mut json))
        .map_err(|error| cannot(error.to_string()))?;
    if json.len() > limits::APPLY_BYTES {
        return Err(cannot(format!("it is longer than {most} bytes")));
    }
    let site: Site =
        serde_json::from_slice(&json).map_err(|error| cannot(link::explain(&error)))?;
    link::check(&site).map_err(|broken| StartError::BrokenSite {
        file: file.into(),
        broken,
    })?;
    if site.revision == 0 {
        return Err(cannot(IS_A_REST.into()));
    }
    Ok(site)
}

/// The address that this machine uses towards other networks. Nothing is sent to find out.
pub fn default_address() -> Result<Ipv4Addr, StartError> {
    // An address that belongs to nobody, so it is on the other side of the default route.
    let nobody = (Ipv4Addr::new(192, 0, 2, 1), 9);
    let found = bind((Ipv4Addr::UNSPECIFIED, 0).into()).and_then(|socket| {
        SockRef::from(&socket).connect(&SocketAddr::from(nobody).into())?;
        socket.local_addr()
    });
    match found.map(|found| found.ip()) {
        Ok(IpAddr::V4(address)) if !address.is_unspecified() => Ok(address),
        _ => Err(StartError::NoAddress),
    }
}

/// Nobody can give this a name, so it asks nobody for an address.
#[expect(clippy::disallowed_methods, reason = "it takes only an address")]
pub fn bind(at: SocketAddr) -> io::Result<UdpSocket> {
    UdpSocket::bind(at)
}

pub fn open_port(listen: Ipv4Addr, port: u16) -> Result<UdpSocket, StartError> {
    let open = || {
        let socket = bind((listen, port).into())?;
        socket.set_nonblocking(true)?;
        Ok(socket)
    };
    let at = SocketAddr::from((listen, port));
    open().map_err(|error| StartError::Port { at, error })
}

/// For switches and routers on the way, so that calls come before downloads. These are the classes of
/// RFC 4594, in the byte of the IP header that has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Mark {
    /// Class selector 3.
    Signalling = 24 << 2,
    /// Expedited forwarding.
    Sound = 46 << 2,
}

/// Calls work without it, so nothing ends if the system refuses.
pub fn mark<'a, S: AsFd + 'a>(sockets: impl IntoIterator<Item = &'a S>, mark: Mark) {
    let set = |socket: &S| SockRef::from(socket).set_tos_v4(mark as u32);
    // If it refuses one, it refuses all.
    if let Some(error) = sockets.into_iter().find_map(|socket| set(socket).err()) {
        warn!(?mark, %error, "packets go out without a mark that would let them go first");
    }
}

/// Every port is an open file. Some systems allow only 256 of them, unless a program asks.
pub fn allow_open_files(ports: usize) -> Result<(), StartError> {
    /// For the log, the poll, the site and what comes later.
    const OTHERS: u64 = 256;
    let needed = u64::try_from(ports)
        .unwrap_or(u64::MAX)
        .saturating_add(OTHERS);
    let Rlimit { current, maximum } = getrlimit(Resource::Nofile);
    if current.is_none_or(|current| current >= needed) {
        return Ok(());
    }
    let current = Some(maximum.map_or(needed, |maximum| maximum.min(needed)));
    setrlimit(Resource::Nofile, Rlimit { current, maximum })
        .map_err(|error| StartError::System(error.into()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::link::WARNING_CHARACTERS;

    const EXAMPLE: &str = include_str!("../../link/testdata/site.json");

    fn settings(set: &[(&str, &str)]) -> Result<Settings, String> {
        let find = |name| {
            let mut all = set.iter();
            Ok(all.find(|(n, _)| *n == name).map(|(_, v)| (*v).into()))
        };
        Settings::from_lookup(find).map_err(|error| error.to_string())
    }

    #[test]
    fn what_is_not_set_has_a_sensible_value() {
        let settings = settings(&[]).unwrap();
        assert_eq!(settings.site_file, None);
        assert_eq!(settings.socket, Path::new("/run/engine/engine.sock"));
        assert_eq!(settings.data, Path::new("/var/lib/engine"));
        assert_eq!(settings.voicemail, Path::new("/voicemail"));
        assert_eq!(settings.voicemail_bytes, limits::VOICEMAIL_BYTES);
        assert_eq!((settings.address, settings.listen), (None, None));
        assert_eq!(settings.place, Place::Office);
        let is_local = |address: &str| {
            let address = address.parse().unwrap();
            settings.local.iter().any(|net| net.contains(address))
        };
        for (address, expected) in [
            ("10.0.0.1", true),
            ("172.16.0.1", true),
            ("172.31.255.255", true),
            ("192.168.255.1", true),
            ("9.255.255.255", false),
            ("172.32.0.1", false),
            ("192.169.0.1", false),
            ("127.0.0.1", false),
            ("203.0.113.1", false),
        ] {
            assert_eq!(is_local(address), expected, "{address}");
        }
        assert!(settings.emergency_without_sign_in);
        assert_eq!(settings.phone_port, 5060);
        assert_eq!(settings.sound_ports, 10000..=10519);
        assert_eq!(settings.app_sound_port, 3478);
        assert_eq!(settings.apps_socket, Path::new("/run/apps/ws.sock"));
        assert_eq!(settings.line_ports, Some(limits::TRUNK_PORTS));
        assert_eq!(settings.machine, None);
        assert_eq!(settings.calls, calls::Settings::default());
    }

    /// The server reads the same setting, and both have to mean the same space.
    #[test]
    fn the_space_for_messages_is_what_the_server_makes_of_it() {
        let bytes = |value| {
            let settings = settings(&[(VOICEMAIL_MB, value)]).unwrap();
            settings.voicemail_bytes
        };
        assert_eq!(limits::VOICEMAIL_BYTES, 2_000_000_000);
        assert_eq!(bytes("10"), 10_000_000);
        assert_eq!(bytes("1000000000"), 1_000_000_000_000_000);
        for wrong in ["9", "0", "1000000001", "-1", "many"] {
            assert_eq!(bytes(wrong), limits::VOICEMAIL_BYTES, "{wrong}");
        }
    }

    #[test]
    fn everything_can_be_set() {
        let changed = settings(&[
            (SITE_FILE, "/site.json"),
            (ADDRESS, "192.168.1.5"),
            (LISTEN, "0.0.0.0"),
            (EXTERNAL_ADDRESS, "203.0.113.7"),
            (PLACE, "cloud"),
            (LOCAL_NETS, "192.168.1.0/24, 127.0.0.1"),
            (EMERGENCY_WITHOUT_SIGN_IN, "no"),
            (MOST_MINUTES, "3000"),
            (MOST_OVERSEAS_MINUTES, "60"),
            (MACHINE, "4c4c4544-0042"),
            (VOICEMAIL_MB, "500"),
            (LOG, "info,sip=debug"),
            (PHONE_PORT, "5070"),
            (LINE_PORTS, "5072-5091"),
            (SOUND_PORTS, "10000-10039"),
            (APP_SOUND_PORT, "3479"),
            (SOCKET, "/tmp/engine.sock"),
            (APPS_SOCKET, "/tmp/ws.sock"),
            (DATA, "/tmp/data"),
            (VOICEMAIL, "/tmp/voicemail"),
            (RING_SECONDS, "3"),
            (MAX_CALL_SECONDS, "15"),
            (SENTENCE, "notes"),
        ]);
        let expected = Settings {
            site_file: Some("/site.json".into()),
            address: Some(Ipv4Addr::new(192, 168, 1, 5)),
            listen: Some(Ipv4Addr::UNSPECIFIED),
            external: Some(Ipv4Addr::new(203, 0, 113, 7)),
            place: Place::Cloud,
            local: ["192.168.1.0/24", "127.0.0.1/32"]
                .map(|net| net.parse().unwrap())
                .into(),
            emergency_without_sign_in: false,
            machine: Id::parse("4c4c4544-0042"),
            log: "info,sip=debug".parse().unwrap(),
            phone_port: 5070,
            line_ports: Some(5072..=5091),
            sound_ports: 10000..=10039,
            app_sound_port: 3479,
            socket: "/tmp/engine.sock".into(),
            apps_socket: "/tmp/ws.sock".into(),
            data: "/tmp/data".into(),
            voicemail: "/tmp/voicemail".into(),
            voicemail_bytes: 500_000_000,
            calls: calls::Settings {
                ring: Some(Duration::from_secs(3)),
                longest_call: Duration::from_secs(15),
                most_minutes: 3000,
                most_overseas_minutes: 60,
            },
            no_numbers: Vec::new(),
            wants_notes: true,
            for_tests: FOR_TESTS.into(),
        };
        assert_eq!(changed, Ok(expected));
    }

    #[test]
    fn in_a_data_centre_only_networks_in_the_list_are_local() {
        let local = |set| settings(set).unwrap().local;
        assert_eq!(local(&[(PLACE, "office")]), local(&[]));
        assert_eq!(local(&[(PLACE, "cloud")]), []);
        assert_eq!(local(&[(PLACE, "cloud"), (LOCAL_NETS, "")]), []);
        let named = local(&[(PLACE, "cloud"), (LOCAL_NETS, "10.1.0.0/16")]);
        assert_eq!(named, ["10.1.0.0/16".parse::<Net>().unwrap()]);
    }

    #[test]
    fn a_desk_phone_needs_an_ipv4_network() {
        for (place, nets, expected) in [
            ("office", "", false),
            ("cloud", "", true),
            ("office", "fd00::/8", true),
            ("cloud", "fd00::/8, 2001:db8::/32", true),
            ("office", "fd00::/8, 192.168.1.0/24", false),
            ("cloud", "10.9.0.0/16", false),
        ] {
            let settings = settings(&[(PLACE, place), (LOCAL_NETS, nets)]).unwrap();
            assert_eq!(settings.is_shut(), expected, "{place}: {nets}");
        }
    }

    #[test]
    fn lines_have_to_be_told_an_address_on_the_internet() {
        for (external, office, expected) in [
            ("", [192, 168, 1, 5], true),
            ("", [203, 0, 113, 7], false),
            ("203.0.113.7", [192, 168, 1, 5], false),
            ("10.1.2.3", [192, 168, 1, 5], true),
            ("10.1.2.3", [203, 0, 113, 7], true),
        ] {
            let settings = settings(&[(EXTERNAL_ADDRESS, external)]).unwrap();
            let is_hidden = settings.is_hidden(office.into());
            assert_eq!(is_hidden, expected, "{external} {office:?}");
        }
    }

    #[test]
    fn a_list_with_this_machine_in_it_is_told_only_in_a_data_centre() {
        let office = IpAddr::from([10, 1, 2, 3]);
        let route = Some(Ipv4Addr::new(10, 2, 0, 1));
        let told = Some(HAS_THIS_MACHINE);
        for (place, nets, listen, expected) in [
            ("cloud", "10.9.0.0/16", "", None),
            ("cloud", "10.9.0.0/16", "0.0.0.0", None),
            ("cloud", "10.9.0.0/16, 10.1.0.0/16", "", told),
            ("cloud", "10.9.0.0/16", "10.9.0.1", told),
            ("cloud", "10.2.0.0/16", "0.0.0.0", told),
            ("cloud", "10.2.0.0/16, 203.0.113.0/24", "", Some(HAS_BOTH)),
            ("cloud", "", "", None),
            ("office", "10.1.0.0/16, 10.2.0.0/16", "", None),
            ("", "", "", None),
        ] {
            let set = [(PLACE, place), (LOCAL_NETS, nets), (LISTEN, listen)];
            let settings = settings(&set).unwrap();
            assert_eq!(settings.warning_at(office, route), expected, "{set:?}");
            assert_eq!(settings.warning(), None);
        }
    }

    #[test]
    fn a_public_network_in_the_list_is_told_everywhere() {
        let inside = "10.0.0.0/8, 10.7.0.0/16, 172.16.0.0/12, 172.31.255.0/24, 192.168.0.0/16, \
                      100.64.0.0/10, 100.127.1.1, 127.0.0.0/8, 169.254.0.0/16";
        let outside = "203.0.113.0/24, 198.51.100.7, 172.0.0.0/8, 172.16.0.0/11, 172.32.0.0/16, \
                       192.0.0.0/8, 192.168.0.0/15, 100.64.0.0/9, 100.128.0.0/16, 126.0.0.0/8, \
                       169.254.0.0/15";
        let no_ports = "2001:db8::/32, fd00::/8";
        for place in ["office", "cloud"] {
            let warning = |nets: &str| {
                let settings = settings(&[(PLACE, place), (LOCAL_NETS, nets)]).unwrap();
                settings.warning_at(IpAddr::from([192, 0, 2, 1]), None)
            };
            let one_by_one = inside.split(", ").chain(no_ports.split(", "));
            for net in one_by_one.chain([inside]) {
                assert_eq!(warning(net), None, "{net}");
            }
            for net in outside.split(", ") {
                let expected = match (place, net) {
                    // That one has the office address.
                    ("cloud", "192.0.0.0/8") => HAS_BOTH,
                    _ => HAS_A_PUBLIC_ONE,
                };
                assert_eq!(warning(net), Some(expected), "{net}");
                let among_others = format!("{inside}, {net}");
                assert_eq!(warning(&among_others), Some(expected), "{net}");
            }
        }
    }

    #[test]
    fn what_is_told_about_the_list_is_told_whole() {
        for text in [HAS_THIS_MACHINE, HAS_A_PUBLIC_ONE, HAS_BOTH] {
            assert!(text.starts_with(LOCAL_NETS), "{text}");
            assert!(text.chars().count() <= WARNING_CHARACTERS, "{text}");
        }
    }

    #[test]
    fn a_setting_for_tests_is_named_in_a_warning() {
        let warning = |set| settings(set).unwrap().warning();
        assert_eq!(warning(&[(LOG, "debug"), (DATA, "")]), None);
        let said = warning(&[(LOG, "debug"), (DATA, "/tmp"), (RING_SECONDS, "3")]).unwrap();
        let end = "them: RUSTERISK_TEST_DATA, RUSTERISK_TEST_RING_SECONDS";
        assert!(said.ends_with(end), "{said}");
    }

    /// Two ports for each leg, and those for 60 legs are for calls to emergency services.
    #[test]
    fn the_log_and_the_status_say_for_how_many_legs_the_ports_are_enough() {
        let usual = settings(&[]).unwrap();
        assert_eq!(usual.room(), "200 ordinary legs and 60 about 000");
        for (ports, room) in [
            ("10000-10519", "200 ordinary legs and 60 about 000"),
            ("10000-10139", "10 ordinary legs and 60 about 000"),
            ("10000-10121", "1 ordinary legs and 60 about 000"),
            ("10000-10119", "60 legs in all"),
            ("10000-10039", "20 legs in all"),
        ] {
            let settings = settings(&[(PHONE_PORT, "5070"), (SOUND_PORTS, ports)]).unwrap();
            assert_eq!(settings.room(), room);
            let said = settings.warning().unwrap();
            // Near its start, because the status cuts off what is too long.
            assert!(
                said.contains(&format!(" for tests, with ports for {room}, and")),
                "{said}"
            );
        }
    }

    #[test]
    fn an_empty_variable_counts_as_not_set() {
        let names = [
            ADDRESS,
            LISTEN,
            EXTERNAL_ADDRESS,
            PLACE,
            LOCAL_NETS,
            EMERGENCY_WITHOUT_SIGN_IN,
            MOST_MINUTES,
            MOST_OVERSEAS_MINUTES,
            MACHINE,
            LOG,
            PHONE_PORT,
            LINE_PORTS,
            SOUND_PORTS,
            SOCKET,
            DATA,
            RING_SECONDS,
            MAX_CALL_SECONDS,
            SENTENCE,
        ];
        assert_eq!(settings(&names.map(|name| (name, ""))), settings(&[]));
    }

    #[test]
    fn a_wrong_value_is_refused_and_its_setting_named() {
        for (name, value) in [
            (SITE_FILE, ""),
            (ADDRESS, "pbx.example.com"),
            (ADDRESS, "::1"),
            (ADDRESS, "0.0.0.0"),
            (ADDRESS, "255.255.255.255"),
            (ADDRESS, "224.0.0.1"),
            (LISTEN, "192.168.1"),
            (EXTERNAL_ADDRESS, "pbx.example.com"),
            (EXTERNAL_ADDRESS, "2001:db8::1"),
            (EXTERNAL_ADDRESS, "0.0.0.0"),
            (EXTERNAL_ADDRESS, "127.0.0.1"),
            (EXTERNAL_ADDRESS, "169.254.1.1"),
            (EXTERNAL_ADDRESS, "255.255.255.255"),
            (PLACE, "Cloud"),
            (PLACE, "home"),
            (LOCAL_NETS, "192.168.1.0/33"),
            (LOCAL_NETS, "192.168.1.0/24,"),
            (LOCAL_NETS, "0.0.0.0/0"),
            (LOCAL_NETS, "192.168.1.0/24, 128.0.0.0/7"),
            (LOCAL_NETS, "::ffff:10.9.0.0/112"),
            (LOCAL_NETS, "10.1.0.0/16, ::ffff:203.0.113.7"),
            (EMERGENCY_WITHOUT_SIGN_IN, "true"),
            (MACHINE, "this one"),
            (LOG, "loud"),
            (LOG, "sip"),
            (PHONE_PORT, "65536"),
            (LINE_PORTS, "5062"),
            (LINE_PORTS, "5062-5061"),
            (LINE_PORTS, "5062-5082"),
            (LINE_PORTS, "0-19"),
            (LINE_PORTS, "65530-65536"),
            (SOUND_PORTS, "10000"),
            (SOUND_PORTS, "10001-10040"),
            (SOUND_PORTS, "10000-10040"),
            (SOUND_PORTS, "10039-10000"),
            (SOUND_PORTS, "0-39"),
            (SOUND_PORTS, "10000-70001"),
            (RING_SECONDS, "-1"),
            (RING_SECONDS, "2.5"),
            (MAX_CALL_SECONDS, "an hour"),
            (SENTENCE, "yes"),
        ] {
            let error = settings(&[(name, value)]).unwrap_err();
            assert!(error.starts_with(&format!("{name}: has to ")), "{error}");
        }
    }

    /// An engine that did not begin would be worse, because then nobody could call for help.
    #[test]
    fn a_wrong_limit_for_minutes_counts_as_none() {
        for value in ["-1", "2.5", "1e3", "a lot", "300 ", "4294967296"] {
            let set = [(MOST_MINUTES, value), (MOST_OVERSEAS_MINUTES, "7")];
            let settings = settings(&set).unwrap();
            assert_eq!(settings.calls.most_minutes, 0, "{value}");
            assert_eq!(settings.calls.most_overseas_minutes, 7);
            let said: Vec<_> = settings.about_numbers().collect();
            let expected = "RUSTERISK_MOST_MINUTES_A_DAY is no whole number of minutes, so it \
                            counts as 0.";
            assert_eq!(said, [expected.into()]);
        }
        let not_text = Settings::from_lookup(|name| match name {
            MOST_OVERSEAS_MINUTES => Err(wrong(name, "is not UTF-8")),
            _ => Ok(None),
        });
        assert_eq!(not_text.unwrap().no_numbers, [MOST_OVERSEAS_MINUTES]);
    }

    fn read(json: &str) -> Result<Site, String> {
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(file.path(), json).unwrap();
        read_site(file.path()).map_err(|error| {
            let error = error.to_string();
            assert!(error.contains(file.path().to_str().unwrap()), "{error}");
            error
        })
    }

    #[test]
    fn a_good_site_is_read_as_it_is() {
        let site = read(EXAMPLE).unwrap();
        assert_eq!(site.revision, 7);
        assert_eq!(site.extensions.len(), 2);
        // As long as a site may be, and then one byte more.
        let spaces = " ".repeat(limits::APPLY_BYTES - EXAMPLE.len());
        assert_eq!(read(&format!("{EXAMPLE}{spaces}")), Ok(site));
        let error = read(&format!("{EXAMPLE}{spaces} ")).unwrap_err();
        assert!(error.contains("longer than 3145728 bytes"), "{error}");
    }

    #[test]
    fn a_site_that_cannot_be_used_says_why_and_quotes_no_secret() {
        for (from, to, expected) in [
            ("\"format\": 1,", "", "missing field `format`"),
            ("\"revision\"", "\"version\"", "unknown field `version`"),
            ("\"port\": null", "\"port\": \"hunter2\"", "a value is not"),
            ("\"format\":", "\"format\"", "expected `:` at line 2"),
            (
                "\"102\"",
                "\"101\"",
                "\n  extension b60e3a5d18c7429f9e02d47f6a1c8b35: Each extension",
            ),
            ("\"format\": 1,", "\"format\": 2,", "\n  site: The format"),
            ("\"revision\": 7", "\"revision\": 0", "has to be 1 or more"),
        ] {
            let json = EXAMPLE.replacen(from, to, 1);
            let error = read(&json).unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert!(!error.contains("hunter2"), "{error}");
        }
        let missing = read_site(Path::new("/nowhere/site.json"));
        let error = missing.unwrap_err().to_string();
        assert!(error.contains("/nowhere/site.json"), "{error}");
        assert!(error.contains("No such file"), "{error}");
    }

    #[test]
    fn many_broken_rows_are_cut_short() {
        let broken = |row| Broken {
            row: format!("extension {row}").into(),
            rule: "Wrong.".into(),
        };
        let text = |count| rows(&(0..count).map(broken).collect::<Vec<_>>());
        let most = limits::BROKEN_ROWS_TOLD;
        assert_eq!(text(most).lines().count(), 1 + most);
        assert!(text(most).ends_with("extension 99: Wrong."));
        assert!(text(most + 5).ends_with("\n  and 5 more"));
    }

    #[test]
    fn a_broken_row_shows_only_the_beginning_of_the_name_of_a_phone() {
        let broken = Broken {
            row: "device d3f9c2a81b7e4d605".into(),
            rule: "Wrong.".into(),
        };
        assert_eq!(rows(&[broken]), "\n  device d3f9...: Wrong.");
    }

    #[test]
    fn packets_are_marked() {
        let [first, second] = [(); 2].map(|()| UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap());
        for (kind, expected) in [(Mark::Signalling, 0x60), (Mark::Sound, 0xb8)] {
            mark([&first, &second], kind);
            for socket in [&first, &second] {
                assert_eq!(SockRef::from(socket).tos_v4().unwrap(), expected);
            }
        }
    }

    #[test]
    fn ports_can_be_more_than_the_system_allows_at_first() {
        let now = || getrlimit(Resource::Nofile).current;
        let before = now();
        allow_open_files(before.map_or(520, |now| usize::try_from(now).unwrap())).unwrap();
        // It asks for more, and never for less than there was.
        assert!(now().is_none_or(|now| before.is_some_and(|before| now >= before)));
    }
}
