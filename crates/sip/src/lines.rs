//! Calls to the outside, on a phone line: where one goes, and how the provider wants it to be
//! written. `docs/ARCHITECTURE.md` has the table, see "How a line talks to its provider".

mod address;
mod calls_in;
mod sign_in;
pub mod signature;

use std::{collections::BTreeMap, net::SocketAddr, time::Duration};

use link::{NumberFormat, ShownIn, Trunk};
use tracing::{info, warn};
use types::{FullNumber, Lane, Shown, ToSend, limits};

pub use self::{
    address::{LineAt, Places},
    sign_in::{Around, LineLook, Upkeep},
};
use crate::{
    Path, Settings, caller, complaints::Complaints, dialog::Us, escaped, message::SIP_PORT,
    pace::Pace,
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
    pub(crate) fn us(&self, reach: Reach, path: Path) -> Us {
        let port = match path {
            Path::Udp { socket, .. } => port(socket),
            Path::App { .. } => return Us::Connected,
        };
        let public = self.public.filter(|_| reach == Reach::Outside);
        let (address, port) = (
            public.unwrap_or(self.office.ip()),
            port.unwrap_or(self.office.port()),
        );
        Us::At(SocketAddr::new(address, port))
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

/// The way to this address for whatever belongs to this line.
fn path_to(line: &Trunk, remote: SocketAddr) -> Option<Path> {
    let socket = socket(line.our_port)?;
    Some(Path::Udp { socket, remote })
}

pub fn reach(line: &Trunk) -> Reach {
    match line.inside {
        true => Reach::Inside,
        false => Reach::Outside,
    }
}

/// Says once for each site which of its lines cannot be called yet, or only for help. A call to one
/// of them is refused at once, and the next line has its turn.
pub fn tell_who_waits(lines: &[Trunk], places: &Places) {
    let why = |line: &Trunk| places.path(line, Lane::Ordinary).err();
    let waits = |line: &Trunk| Some(format!("{} ({})", line.id, why(line)?));
    let waits: Vec<String> = lines.iter().filter_map(waits).collect();
    if !waits.is_empty() {
        let lines = waits.join(", ");
        info!(%lines, "not every call can go out on these phone lines yet");
    }
}

/// Requests on the ports of lines that belong to no call there. Each port counts by itself, so what
/// one provider sends takes nothing from another.
#[derive(Debug, Default)]
pub struct BesideCalls(BTreeMap<u16, Port>);

/// What one of them wants. Calls have a pace of their own, so nothing else can keep them out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beside {
    Call,
    SignIn,
    Other,
}

#[derive(Debug)]
struct Port {
    calls: Pace,
    replies: Pace,
    calls_without_reply: Complaints,
    without_reply: Complaints,
}

impl Default for Port {
    fn default() -> Self {
        let complaints = || Complaints::every(limits::EMERGENCY_LOG_EVERY);
        Self {
            calls: Pace::default(),
            replies: Pace::default(),
            calls_without_reply: complaints(),
            without_reply: complaints(),
        }
    }
}

impl BesideCalls {
    /// Whether one more gets a reply. No provider signs in with us, so a `REGISTER` never does.
    ///
    /// Nobody hears "busy" only because many call at once: a provider sends a call again that gets
    /// no reply, and then it has its turn.
    pub fn may_reply(&mut self, now: Duration, path: Path, what: Beside) -> bool {
        let Path::Udp { socket, .. } = path else {
            return true;
        };
        let Some(port) = port(socket) else {
            return true;
        };
        let own = self.0.entry(port).or_default();
        let may = match what {
            Beside::Call => own.calls.take(now, limits::LINE_CALLS_PER_SECOND),
            Beside::SignIn => false,
            Beside::Other => own.replies.take(now, limits::LINE_REPLIES_PER_SECOND),
        };
        if may {
            return true;
        }
        if what == Beside::Call {
            if let Some(unsaid) = own.calls_without_reply.add(now) {
                warn!(
                    unsaid,
                    port,
                    "a new call on a phone line gets no reply yet: there are too many within a \
                     second"
                );
            }
        } else if let Some(unsaid) = own.without_reply.add(now) {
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

/// A number as this provider wants to have it.
fn written(line: &Trunk, number: &FullNumber) -> String {
    match line.sends {
        NumberFormat::National => number.national(),
        NumberFormat::NationalWithoutZero => number.national_without_zero(),
        NumberFormat::International => number.as_str().trim_start_matches('+').to_owned(),
        NumberFormat::InternationalWithPlus => number.as_str().to_owned(),
    }
}

/// The address of somebody at the provider, or of the provider itself, as a request names it.
fn at_provider(line: &Trunk, user: Option<&str>) -> String {
    let user = user.map(|user| format!("{user}@")).unwrap_or_default();
    let port = line.port.filter(|port| *port != SIP_PORT);
    match (&line.domain, port) {
        (Some(domain), _) => format!("sip:{user}{domain}"),
        (None, Some(port)) => format!("sip:{user}{}:{port}", line.server),
        (None, None) => format!("sip:{user}{}", line.server),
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

/// `us`: the host that stands in our own addresses, unless the line signs in. Then the provider
/// knows it by its name there, as in `REGISTER`.
pub fn words(line: &Trunk, number: &ToSend, shown: &Shown, us: &str) -> Words {
    let written = |number: &FullNumber| written(line, number);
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
    let (sign_in, host) = match &line.sign_in {
        Some(sign_in) => (Some(&sign_in.user), domain),
        None => (None, us),
    };
    let address = shows
        .as_deref()
        .map(|it| format!("<sip:{}@{host}>", escaped(it)));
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
    let own_name = line.from_user.as_ref().or(sign_in);
    let own_name = own_name.filter(|_| line.shown_in != ShownIn::From);
    let user = shows.map(|number| own_name.map_or(number, |name| name.to_string()));
    // Whoever does not show a number shows no name.
    let name = shown.name.clone().filter(|_| user.is_some());
    let from = |name| {
        let number = user.as_deref().map(Into::into);
        caller(&Shown { number, name }, host)
    };
    Words {
        target: at_provider(line, Some(&called)),
        from: from(name),
        nameless: from(None),
        to: format!("<sip:{called}@{domain}>"),
        more: more.into_iter().collect(),
    }
}
