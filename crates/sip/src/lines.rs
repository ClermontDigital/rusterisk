//! Calls to the outside, on a phone line: where one goes, and how the provider wants it to be
//! written. `docs/ARCHITECTURE.md` has the table, see "How a line talks to its provider".

#[cfg_attr(not(test), expect(dead_code, reason = "no call comes in yet"))]
pub mod calls_in;
#[cfg_attr(not(test), expect(dead_code, reason = "no line signs in yet"))]
pub mod signature;

use std::{
    collections::BTreeMap,
    net::{Ipv4Addr, SocketAddr},
    time::Duration,
};

use link::{NumberFormat, ShownIn, Trunk};
use tracing::info;
use types::{FullNumber, Shown, ToSend, limits};

use crate::{
    Path, Settings, caller, complaints::Complaints, escaped, message::SIP_PORT, pace::Pace,
};

/// Which of our two addresses somebody knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// The office address: phones, and lines behind a network of our own.
    Inside,
    /// The public one.
    Outside,
}

impl Settings {
    /// Our address, as we write it to somebody at the other end of this path.
    pub(crate) fn us(&self, reach: Reach, path: Path) -> SocketAddr {
        let public = self.public.filter(|_| reach == Reach::Outside);
        let port = match path {
            Path::Udp { socket, .. } => port(socket),
            Path::App { .. } => None,
        };
        let (address, port) = (
            public.unwrap_or(self.office.ip()),
            port.unwrap_or(self.office.port()),
        );
        SocketAddr::new(address, port)
    }
}

/// The socket of the line that has this port.
pub fn socket(our_port: u16) -> Option<u16> {
    let mut sockets = limits::TRUNK_PORTS.zip(1..);
    sockets.find_map(|(port, socket)| (port == our_port).then_some(socket))
}

/// `None` for the socket of desk phones.
pub fn port(socket: u16) -> Option<u16> {
    let mut sockets = limits::TRUNK_PORTS.zip(1..);
    sockets.find_map(|(port, other)| (other == socket).then_some(port))
}

/// Where calls on this line go. The error says why none can go out yet. Whoever looks up names, and
/// whoever signs what a provider challenges, begins here.
pub fn path(line: &Trunk) -> Result<Path, &'static str> {
    if line.sign_in.is_some() {
        return Err("it needs a sign-in");
    }
    let server: Ipv4Addr = line.server.parse().map_err(|_| "its server is a name")?;
    let socket = socket(line.our_port).ok_or("its port is not one for lines")?;
    let remote = (server, line.port.unwrap_or(SIP_PORT)).into();
    Ok(Path::Udp { socket, remote })
}

pub fn reach(line: &Trunk) -> Reach {
    match line.inside {
        true => Reach::Inside,
        false => Reach::Outside,
    }
}

/// Says once for each site which of its lines cannot be called yet. A call to one of them is
/// refused at once, and the next line has its turn.
pub fn tell_who_waits(lines: &[Trunk]) {
    let waits = |line: &Trunk| Some(format!("{} ({})", line.id, path(line).err()?));
    let waits: Vec<String> = lines.iter().filter_map(waits).collect();
    if !waits.is_empty() {
        let lines = waits.join(", ");
        info!(%lines, "no call can go out on these phone lines yet");
    }
}

/// Requests on the ports of lines that belong to no call there. Each port counts by itself, so what
/// one provider sends takes nothing from another.
#[derive(Debug, Default)]
pub struct BesideCalls(BTreeMap<u16, Port>);

#[derive(Debug)]
struct Port {
    replies: Pace,
    without_reply: Complaints,
}

impl Default for Port {
    fn default() -> Self {
        Self {
            replies: Pace::default(),
            without_reply: Complaints::every(limits::EMERGENCY_LOG_EVERY),
        }
    }
}

impl BesideCalls {
    /// Whether one more gets a reply. No provider signs in with us, so a `REGISTER` never does.
    pub fn may_reply(&mut self, now: Duration, path: Path, is_register: bool) -> bool {
        let Path::Udp { socket, .. } = path else {
            return true;
        };
        let Some(port) = port(socket) else {
            return true;
        };
        let own = self.0.entry(port).or_default();
        if !is_register && own.replies.take(now, limits::LINE_REPLIES_PER_SECOND) {
            return true;
        }
        if let Some(unsaid) = own.without_reply.add(now) {
            info!(
                unsaid,
                port,
                "a request on a phone line gets no reply: it belongs to no call, and there are \
                 too many, or somebody wants to sign in there"
            );
        }
        false
    }
}

/// What a provider reads in our `INVITE`.
#[derive(Debug)]
pub struct Words {
    /// The address in the first line.
    pub target: String,
    /// `From` and `To` without tags.
    pub from: String,
    pub to: String,
    /// `From` without the name of the caller.
    pub nameless: String,
    pub more: Vec<(&'static str, String)>,
}

/// `us`: the host that stands in our own addresses.
pub fn words(line: &Trunk, number: &ToSend, shown: &Shown, us: &str) -> Words {
    let written = |number: &FullNumber| match line.sends {
        NumberFormat::National => number.national(),
        NumberFormat::NationalWithoutZero => number.national_without_zero(),
        NumberFormat::International => number.as_str().trim_start_matches('+').to_owned(),
        NumberFormat::InternationalWithPlus => number.as_str().to_owned(),
    };
    let main_number = || written(&line.main_number);
    let (called, shows) = match number {
        // Whoever calls, they have to see where the office is.
        ToSend::Emergency(number) => (number.to_send().to_owned(), Some(main_number())),
        ToSend::Number(number) => {
            let shows = shown.number.as_deref().map(FullNumber::parse);
            let shows = shows.map(|it| it.map_or_else(|_| main_number(), |it| written(&it)));
            (written(number), shows)
        }
    };
    let domain = line.domain.as_deref().unwrap_or(&line.server);
    let port = line.port.filter(|port| *port != SIP_PORT);
    let target = match port.filter(|_| line.domain.is_none()) {
        Some(port) => format!("sip:{called}@{domain}:{port}"),
        None => format!("sip:{called}@{domain}"),
    };
    let address = shows
        .as_deref()
        .map(|it| format!("<sip:{}@{us}>", escaped(it)));
    let more = match (line.shown_in, address) {
        (_, None) => Some(("Privacy", "id".to_owned())),
        (ShownIn::AssertedIdentity, Some(address)) => Some(("P-Asserted-Identity", address)),
        (ShownIn::RemotePartyId, Some(address)) => {
            let value = format!("{address};party=calling;screen=yes;privacy=off");
            Some(("Remote-Party-ID", value))
        }
        (ShownIn::From | ShownIn::Nowhere, Some(_)) => None,
    };
    // Some providers know a line by its name here, and look for the number elsewhere.
    let own_name = line
        .from_user
        .as_deref()
        .filter(|_| line.shown_in != ShownIn::From);
    let user = shows.map(|number| own_name.map_or(number, str::to_owned));
    // Whoever does not show a number shows no name.
    let name = shown.name.clone().filter(|_| user.is_some());
    let from = |name| {
        let number = user.as_deref().map(Into::into);
        caller(&Shown { number, name }, us)
    };
    Words {
        target,
        from: from(name),
        nameless: from(None),
        to: format!("<sip:{called}@{domain}>"),
        more: more.into_iter().collect(),
    }
}
