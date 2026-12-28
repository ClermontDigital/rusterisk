//! SIP, written from the RFCs.
//!
//! `Sip` takes packets and orders, and gives packets and events. It has no sockets, no clock and no
//! threads. `crates/engine` gives it those.
//!
//! A packet passes `gate`, then `message` reads it, and only a phone that has shown its password can
//! begin something that is kept (`transaction`, `leg`). For a call for help it is enough to answer a
//! challenge, and `dials` says how often that is. Apps and pages come in through `connections`, and
//! have shown who they are before.

mod answers;
mod asking;
mod auth;
mod complaints;
mod connections;
mod dialog;
mod dials;
mod gate;
mod home;
mod known;
mod leg;
mod legs;
mod lines;
mod message;
mod pace;
mod places;
mod provider;
mod registrar;
mod transaction;
mod whose;

use std::{
    borrow::Cow,
    collections::{BTreeSet, VecDeque},
    mem,
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use link::{PhoneStatus, Site};
use tracing::{debug, error, field::display, info};
use types::{
    CallId, Caller, Cause, Destination, DeviceId, DeviceKind, Dialled, FullNumber, Gone, Lane,
    LegId, Maker, Net, Now, Presence, Random, RecordId, Refusal, Registration, Rejection, Sdp,
    Shown, SignalEvent, SignalOrder, ToSend, TrunkId, WayIn, Where, limits,
};

use crate::{
    answers::Answer,
    asking::Outside,
    auth::{Auth, NotSignedIn, Wish},
    complaints::{Complaints, Strangers, clean, short},
    connections::{Connection, Connections},
    dialog::{Us, tag_of_branch},
    dials::{Dial, Dials, InVain},
    gate::{Dropped, For, Gate},
    home::Homes,
    leg::Whom,
    leg::{Context, Leg, NewCall, Party, Wish as Transfer},
    legs::Legs,
    lines::{Around, Beside, BesideCalls, Places, Reach, Upkeep},
    message::{
        ALLOW, ALLOW_PHONES, Bad, Content, Draft, Echo, Method, Name, Parsed, Request, Response,
    },
    registrar::{Change, Registrar},
    transaction::{Key, Replies},
    whose::Whose,
};
pub use crate::{
    connections::Closing,
    gate::names_an_office,
    home::Home,
    lines::{LineAt, LineLook},
    provider::SeenAt,
};

/// How we call ourselves in messages.
const NAME: &str = "Rusterisk";
/// Whoever dials this gets a leg that breaks, to test that a fault ends one call and no more.
#[cfg(any(test, feature = "faults"))]
const FAULT: &str = "*991";
/// The exchange may not have heard yet of a leg that is younger than this.
const YOUNG: Duration = Duration::from_secs(5);

/// How a message came, or how one gets back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Path {
    /// Socket 0 is the one for desk phones, 1 the one for the line with the first of
    /// `limits::TRUNK_PORTS`, 2 for the one after it, and so on.
    Udp {
        socket: u16,
        remote: SocketAddr,
    },
    App {
        connection: u64,
    },
}

impl Path {
    /// Whether this is the socket of a phone line, also if no line has it now.
    fn is_of_a_line(self) -> bool {
        matches!(self, Self::Udp { socket: 1.., .. })
    }

    fn remote(&self) -> Option<SocketAddr> {
        match self {
            Self::Udp { remote, .. } => Some(*remote),
            Self::App { .. } => None,
        }
    }

    /// Where the replies to this request go. A message can only say to which port, never to which
    /// address.
    fn for_replies(self, echo: &Echo) -> Self {
        match (self, echo.port) {
            (Self::Udp { socket, mut remote }, Some(port)) => {
                remote.set_port(port);
                Self::Udp { socket, remote }
            }
            (path, _) => path,
        }
    }

    /// The same for every port of an address, because routers change ports whenever they like.
    fn sender(self) -> Self {
        match self {
            Self::Udp { socket, remote } => {
                let remote = SocketAddr::new(remote.ip().to_canonical(), 0);
                Self::Udp { socket, remote }
            }
            app @ Self::App { .. } => app,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The address that phones know. It is written into messages.
    pub office: SocketAddr,
    /// Where we are reached from outside. Lines are told this one, except those that are `inside`.
    /// `None`: they are told the office address.
    pub public: Option<IpAddr>,
    /// Where desk phones may be.
    pub local: Vec<Net>,
    /// Whether a phone there can call for help without a sign-in. Until there is a whole site, it
    /// can in any case.
    pub emergency_without_sign_in: bool,
    /// Whether lines may sign in from here. Not on a copy of the machine that does it already: the
    /// calls would come there and here in turn. Whatever does not sign in is still asked whether it
    /// is there.
    pub signs_in: bool,
}

impl Settings {
    /// Of this machine.
    fn addresses(&self) -> impl Iterator<Item = IpAddr> {
        [Some(self.office.ip()), self.public].into_iter().flatten()
    }
}

/// What came of one call to `Sip`. The caller empties it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Out {
    pub packets: Vec<(Path, Vec<u8>)>,
    pub events: Vec<SignalEvent>,
    /// Connections of apps and pages to close, once `packets` are on their way.
    pub close: Vec<(u64, Closing)>,
}

/// Something that has begun, how much was in `Out` before it, and what is left if it breaks.
#[derive(Debug)]
struct Begun {
    /// The leg as it was before, and when that was.
    spare: Option<(Duration, Leg)>,
    /// Comes out in place of what was begun.
    instead: Out,
    /// If a call for help begins: what the exchange hears of it if it comes to nothing.
    in_vain: Option<(Duration, InVain)>,
    packets: usize,
    events: usize,
    close: usize,
}

/// Who has sent a request.
enum Sender {
    Device(DeviceId),
    /// It has not signed in and calls for help, from where a phone can be.
    Stranger(Answer),
}

pub struct Sip {
    settings: Settings,
    /// The addresses of this machine that the settings do not have.
    machine: Vec<IpAddr>,
    site: Arc<Site>,
    random: Box<dyn Random>,
    gate: Gate,
    places: Places,
    upkeep: Upkeep,
    auth: Auth,
    connections: Connections,
    registrar: Registrar,
    homes: Homes,
    dials: Dials,
    replies: Replies,
    legs: Legs,
    /// The last legs that the exchange has ended and that were not here.
    ended_early: VecDeque<LegId>,
    begun: Option<Begun>,
    cannot_register: Complaints,
    no_list: Complaints,
    ran_out: Complaints,
    cannot_read: Complaints,
    cannot_help: Complaints,
    not_taken: Complaints,
    strangers: Strangers,
    /// The same on the ports of phone lines.
    not_the_provider: Strangers,
    beside_calls: BesideCalls,
    no_place: Complaints,
    breaks: Complaints,
    cannot_call: Complaints,
    new_calls: NewCalls,
    let_through: LetThrough,
    /// Whether the site is only what was left of one. Its revision is 0 then.
    is_rest: bool,
    /// How many legs and names there have been. So none is used twice.
    made: u64,
}

/// Which new calls are taken. Those for help always are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NewCalls {
    #[default]
    All,
    /// Of ordinary ones, only a few that emergency services may be making. See
    /// `SignalOrder::LetThrough`.
    CallsBack,
    OnlyForHelp,
}

/// See `SignalOrder::LetThrough`.
#[derive(Debug, Default)]
struct LetThrough {
    numbers: Vec<FullNumber>,
    /// Those that have come in like that.
    calls: Vec<LegId>,
}

impl Sip {
    pub fn new(settings: Settings, site: Arc<Site>, mut random: Box<dyn Random>) -> Self {
        let mut places = Places::new(settings.local.clone(), settings.addresses().collect());
        places.set_lines(&site.trunks);
        let mut gate = Gate::new(settings.local.clone());
        gate.set_lines(&site.trunks, &places);
        lines::tell_who_waits(&site.trunks, &places);
        Self {
            machine: Vec::new(),
            gate,
            places,
            upkeep: Upkeep::new(&site.trunks, &mut *random),
            auth: Auth::new(&site, &mut *random),
            connections: Connections::default(),
            registrar: Registrar::default(),
            homes: Homes::default(),
            dials: Dials::default(),
            replies: Replies::default(),
            legs: Legs::default(),
            ended_early: VecDeque::new(),
            begun: None,
            cannot_register: Complaints::default(),
            no_list: Complaints::every(limits::EMERGENCY_LOG_EVERY),
            ran_out: Complaints::default(),
            cannot_read: Complaints::default(),
            cannot_help: Complaints::every(limits::EMERGENCY_LOG_EVERY),
            not_taken: Complaints::every(limits::EMERGENCY_LOG_EVERY),
            strangers: Strangers::default(),
            not_the_provider: Strangers::default(),
            beside_calls: BesideCalls::default(),
            no_place: Complaints::every(limits::EMERGENCY_LOG_EVERY),
            breaks: Complaints::default(),
            cannot_call: Complaints::default(),
            new_calls: NewCalls::All,
            let_through: LetThrough::default(),
            is_rest: site.revision == 0,
            made: 0,
            settings,
            site,
            random,
        }
    }

    /// Our address outside is another one now.
    pub fn public(&mut self, now: Now, address: Option<IpAddr>) {
        self.settings.public = address;
        self.update_ours();
        self.upkeep.moved(now.since_start, &self.settings);
    }

    /// See `Settings::signs_in`. It can take a while until somebody knows that.
    pub fn may_sign_in(&mut self, now: Now, may: bool) {
        if mem::replace(&mut self.settings.signs_in, may) != may {
            self.upkeep.may_sign_in(now.since_start);
        }
    }

    /// Which addresses this machine has now, such as one in a VPN. The two in the settings count in
    /// any case. No line can be at one of ours, whatever it names.
    pub fn machine(&mut self, addresses: impl IntoIterator<Item = IpAddr>) {
        self.machine = addresses.into_iter().collect();
        self.update_ours();
    }

    fn update_ours(&mut self) {
        let all = self
            .settings
            .addresses()
            .chain(self.machine.iter().copied());
        self.places.set_ours(all.collect());
    }

    /// The name of the server of a line leads there now, in the order in which they are to be tried.
    /// Only a good answer comes here: one that failed, or that has nothing in it, changes nothing.
    /// If the line has another server by now, this one does not either. What the addresses may be is
    /// looked at here.
    pub fn line_is_at(&mut self, now: Now, found: &LineAt) {
        if !self.places.is_about(found) {
            return;
        }
        let line = found.line;
        if self
            .places
            .answered(now.since_start, line, &found.addresses)
        {
            self.upkeep.has_address(now.since_start, line);
            info!(%line, "it is known now where the server of this phone line is");
        }
        self.gate.set_lines(&self.site.trunks, &self.places);
    }

    /// Where the servers of lines are that have a name, to keep for a restart. The same as before
    /// until something has changed.
    pub fn lines_at(&self) -> Vec<LineAt> {
        self.places.to_keep()
    }

    /// What was kept, also if it comes late. It can be old or damaged, so it is checked like
    /// something from outside.
    pub fn restore_lines(&mut self, now: Now, kept: &[LineAt]) {
        for kept in kept {
            self.places.restore(now.since_start, kept);
        }
        self.gate.set_lines(&self.site.trunks, &self.places);
    }

    /// Has to be called after a panic in any of the functions that take `out`, and only then: with
    /// the same `out`, before anything is taken from it, and before any other function.
    ///
    /// Then what broke has never been, and all other legs go on. So does a call for help that is
    /// connected, unless the step was there to end it.
    ///
    /// Any other leg is `Gone { Broken }`. It is still here, only so that its phone can hear of
    /// that: whoever calls this has to order `End { Broken }` for it at once. If that breaks as
    /// well, or anything after it, the leg is dropped.
    ///
    /// A line stays as it was when the step broke, so what was said about it still holds.
    pub fn recover(&mut self, out: &mut Out) {
        let Some(begun) = self.begun.take() else {
            return;
        };
        out.packets.truncate(begun.packets);
        let broke_at = begun.events.min(out.events.len());
        let is_about_a_line = |event: &SignalEvent| matches!(event, SignalEvent::Trunk { .. });
        let undone = out.events.split_off(broke_at);
        out.events
            .extend(undone.into_iter().filter(is_about_a_line));
        out.close.truncate(begun.close);
        out.packets.extend(begun.instead.packets);
        out.events.extend(begun.instead.events);
        if let Some((now, call)) = begun.in_vain {
            self.in_vain(now, "something broke", call, out);
        }
        if let Some((now, leg)) = begun.spare {
            if let Some(unsaid) = self.breaks.add(now) {
                error!(unsaid, leg = ?leg.id, "a step broke, and the leg is as it was before");
            }
            self.legs.put(now, leg);
        }
    }

    /// What is in `out` by now stays there if something breaks from here on.
    fn begin(&mut self, out: &Out) {
        self.begin_with(None, Out::default(), out);
    }

    fn begin_with(&mut self, spare: Option<(Duration, Leg)>, instead: Out, out: &Out) {
        self.begun = Some(Begun {
            spare,
            instead,
            in_vain: None,
            packets: out.packets.len(),
            events: out.events.len(),
            close: out.close.len(),
        });
    }

    /// An app or a page has come in through a connection, and has shown that it is this device: the
    /// app with its key, the page with a ticket. `address`: where the front has seen it. `false`:
    /// the site has no such app or page now, and the connection is of no use.
    ///
    /// Of the pages of one person, the newest is the phone. An older one is closed, but not in the
    /// middle of a call.
    pub fn opened(
        &mut self,
        now: Now,
        connection: u64,
        device: &DeviceId,
        address: IpAddr,
        out: &mut Out,
    ) -> bool {
        self.begin(out);
        let kind = self.auth.kind(device);
        let Some(kind) = kind.filter(|kind| *kind != DeviceKind::Desk) else {
            return false;
        };
        let now = now.since_start;
        self.connections
            .opened(now, connection, device, kind, address);
        self.close_connections(now, out);
        true
    }

    /// A connection has ended, whoever has ended it. `has_left`: the page has said goodbye, so its
    /// calls end with it. Otherwise they wait for a while whether it comes back by another one.
    pub fn closed(&mut self, now: Now, connection: u64, has_left: bool, out: &mut Out) {
        self.begin(out);
        self.connection_ended(now.since_start, connection, has_left, out);
    }

    fn connection_ended(&mut self, now: Duration, id: u64, has_left: bool, out: &mut Out) {
        let path = Path::App { connection: id };
        let Some(Connection { device, .. }) = self.connections.close(id) else {
            return;
        };
        let legs = self.legs.iter().filter(|leg| leg.path == path);
        // Whoever has left does not hear the rest of a call that has ended either.
        let legs = legs.filter(|leg| has_left || leg.is_open());
        let legs: Vec<_> = legs.map(|leg| leg.id).collect();
        if let Some(contact) = self.registrar.find(&device).filter(|it| it.path == path) {
            if !legs.is_empty() && !has_left {
                let call_id = contact.call_id.clone();
                self.connections.has_left(device.clone(), call_id, path);
            }
            self.registrar.is_cut_off(&device);
            out.events.push(unregistered(device));
        }
        for leg in legs {
            let instead = (!has_left).then(Out::default);
            self.step_or(instead, now, leg, out, |leg, cx| {
                leg.connection_ended(has_left, cx);
            });
        }
    }

    /// An app has signed in here. Whatever connections it had before are of no use to it any more,
    /// and one that is dead would be noticed only later. Of pages, the newest is the phone from its
    /// beginning, and an older one can be in a call.
    fn is_only_at(&mut self, now: Duration, device: &DeviceId, path: Path, out: &mut Out) {
        let Path::App { connection } = path else {
            return;
        };
        if self.auth.kind(device) != Some(DeviceKind::App) {
            return;
        }
        for older in self.connections.older(device, connection) {
            // One that stays only for its call for help goes by itself when that has ended.
            let stays = Path::App { connection: older };
            if self.connections.only_goes_on(stays) {
                continue;
            }
            out.close.push((older, Closing::Over));
            self.connection_ended(now, older, false, out);
        }
    }

    /// Those whose time is over, and those for which a newer page has come. A call holds them.
    fn close_connections(&mut self, now: Duration, out: &mut Out) {
        let legs = &self.legs;
        let has_call = |path| legs.iter().any(|leg| leg.is_open() && leg.path == path);
        let over = self.connections.over(now, has_call);
        for (connection, why) in over {
            out.close.push((connection, why));
            self.connection_ended(now, connection, true, out);
        }
    }

    pub fn received(&mut self, now: Now, path: Path, bytes: &[u8], out: &mut Out) {
        self.begin(out);
        let now = now.since_start;
        if matches!(path, Path::App { .. }) && self.connections.get(path).is_none() {
            debug!(?path, "a message from a connection that is closed");
            return;
        }
        let message = match self.gate.check(path, bytes) {
            Ok(message) => message,
            Err(why) => {
                debug!(?path, ?why, "dropped a packet");
                self.turned_away(now, path, why, bytes, out);
                return;
            }
        };
        let is_only_for_calls = self.gate.is_only_for_calls(path);
        match message::parse(message, path.remote()) {
            Ok(Parsed::Request(request)) => {
                let path = path.for_replies(&request.echo);
                if is_only_for_calls && !self.belongs_to_a_call(path, &request) {
                    debug!(
                        ?path,
                        "a request on a line that is gone, and for no call of it"
                    );
                    return;
                }
                self.request(now, path, &request, out);
            }
            Ok(Parsed::Response(response)) => self.response(now, path, &response, out),
            Ok(Parsed::Refused { code, echo, why }) => {
                let what = match message.starts_with(b"REGISTER ") {
                    true => Beside::SignIn,
                    false => Beside::Other,
                };
                // Which version it is does not matter to a provider, and see `code_for`.
                let code = match code {
                    500.. if path.is_of_a_line() => 400,
                    code => code,
                };
                if !self.cannot_read(now, path, why, bytes, out)
                    && !is_only_for_calls
                    && self.beside_calls.may_reply(now, path, what)
                {
                    let draft = echo.reply(code, &self.auth.tag(&echo));
                    reply_to_stranger(path.for_replies(&echo), &echo, draft, out);
                }
            }
            Err(why) => {
                self.cannot_read(now, path, why.0, bytes, out);
            }
        }
    }

    // A phone that is refused shows only that it does not work. The log says why.

    fn turned_away(
        &mut self,
        now: Duration,
        path: Path,
        why: Dropped,
        bytes: &[u8],
        out: &mut Out,
    ) {
        match why {
            Dropped::Nothing => {}
            Dropped::TooLong => {
                self.cannot_read(now, path, "it is too long", bytes, out);
            }
            Dropped::TooManyHeaders => {
                self.cannot_read(now, path, "it has too many headers", bytes, out);
            }
            Dropped::Stranger => self.stranger(now, path),
        }
    }

    fn stranger(&mut self, now: Duration, path: Path) {
        let Path::Udp { socket, remote } = path else {
            return;
        };
        let address = remote.ip().to_canonical();
        let port = lines::port(socket);
        let strangers = match port {
            None => &mut self.strangers,
            Some(_) => &mut self.not_the_provider,
        };
        let Some((packets, addresses)) = strangers.add(now, address) else {
            return;
        };
        match port {
            None => info!(
                packets,
                %addresses,
                %address,
                "packets from a network where no phone may be"
            ),
            Some(port) => info!(
                packets,
                %addresses,
                %address,
                port,
                "packets to the port of a phone line that do not come from the networks of its \
                 provider"
            ),
        }
    }

    /// A call for help among these has no entry anywhere, because nobody knows who has sent it. So
    /// it has a line of its own, and the phone gets 503 if that is possible. `false` for everything
    /// else, which has had no reply yet. Nobody calls for help on a phone line.
    fn cannot_read(
        &mut self,
        now: Duration,
        path: Path,
        why: &str,
        bytes: &[u8],
        out: &mut Out,
    ) -> bool {
        if path.is_of_a_line() || !message::seems_for_help(bytes) {
            self.unreadable(now, path, why);
            return false;
        }
        if let Some(unsaid) = self.cannot_help.add(now) {
            let address = path.remote().map(|remote| display(remote.ip()));
            error!(
                unsaid,
                address, "a call to emergency services cannot be read, so nobody is called: {why}"
            );
        }
        if let Some(echo) = message::whom_to_tell(bytes, path.remote()) {
            let reply = echo.reply(503, &self.auth.tag(&echo)).finish(None);
            // Anyone can write the address of someone else on it.
            if reply.len() <= bytes.len() {
                out.packets.push((path.for_replies(&echo), reply));
            }
        }
        true
    }

    fn unreadable(&mut self, now: Duration, path: Path, why: &str) {
        let Some(unsaid) = self.cannot_read.add(now) else {
            debug!(?path, why, "a message that cannot be used");
            return;
        };
        let address = path.remote().map(|remote| display(remote.ip()));
        info!(unsaid, address, "a message that cannot be used: {why}");
    }

    pub fn order(&mut self, now: Now, order: SignalOrder, out: &mut Out) {
        self.begin(out);
        let now = now.since_start;
        match order {
            SignalOrder::Call { leg, .. } if self.ended_early.contains(&leg) => {
                debug!(?leg, "a leg has ended before it began");
            }
            SignalOrder::Call {
                leg,
                record,
                to,
                shown,
                call,
                may_be_help,
                sdp,
            } => match to {
                _ if self.legs.has(leg) => {
                    error!(?leg, "a leg cannot be called twice");
                }
                Destination::Contact { device, .. } => {
                    let call = (record, call, may_be_help);
                    self.call(now, (leg, device), &shown, call, &sdp, out);
                }
                Destination::Trunk { trunk, number } => {
                    let names = (leg, record);
                    self.call_line(now, names, (trunk, &number), &shown, &sdp, out);
                }
            },
            SignalOrder::Progress { leg, early } => {
                self.step(now, leg, out, |leg, cx| leg.progress(early.as_ref(), cx));
            }
            SignalOrder::Answer { leg, shown, sdp } => {
                self.step(now, leg, out, |leg, cx| {
                    leg.answer(shown.as_ref(), &sdp, cx);
                });
            }
            SignalOrder::End { leg, why } => {
                self.remember_end(leg);
                self.step_or(None, now, leg, out, |leg, cx| leg.end(why, cx));
            }
            SignalOrder::Offer { leg, id, sdp } => {
                let why = Rejection::NotAcceptable;
                let instead = only(SignalEvent::Rejected { leg, id, why });
                self.step_or(Some(instead), now, leg, out, |leg, cx| {
                    leg.offer(id, sdp, cx);
                });
            }
            SignalOrder::Accept { leg, id, sdp } => {
                self.step(now, leg, out, |leg, cx| leg.accept(id, &sdp, cx));
            }
            SignalOrder::Reject { leg, id, why } => {
                self.step(now, leg, out, |leg, cx| leg.reject(id, why, cx));
            }
            SignalOrder::TransferResult { leg, result } => {
                self.step(now, leg, out, |leg, cx| leg.transferred(result, cx));
            }
            SignalOrder::Ask { leg } => {
                // If it breaks, that says nothing about the phone.
                let phone = Presence::Replied;
                let instead = only(SignalEvent::Asked { leg, phone });
                let mut is_new = false;
                self.step_or(Some(instead), now, leg, out, |leg, _| is_new = leg.ask(now));
                if is_new {
                    self.ask_outside(now, leg, out);
                }
            }
            SignalOrder::LetThrough { numbers } => self.let_through.numbers = numbers,
            SignalOrder::Check { lane, legs } => self.compare(now, lane, &legs, out),
        }
    }

    /// The exchange had no room for this event. If it is about a call for help, the exchange hears
    /// of it within a second, as of a call that is refused here. Its leg has to end all the same.
    pub fn not_heard(&mut self, now: Now, event: SignalEvent, out: &mut Out) {
        self.begin(out);
        let now = now.since_start;
        let is_call = matches!(event, SignalEvent::Called { .. });
        let Some(event) = event.in_vain() else { return };
        let SignalEvent::InVain {
            from,
            address,
            is_at_home,
            ..
        } = &event
        else {
            return;
        };
        let Some(whose) = Whose::new(from, *address, *is_at_home) else {
            return;
        };
        // The others are in the log already.
        if is_call {
            let why = "the queue to the exchange has no room";
            self.log_in_vain(now, why, &whose, &event);
        }
        self.dials.not_heard(now, whose, event);
    }

    /// The exchange hears of every call for help that it has not heard of yet. Has to be called
    /// before it is told to stop.
    pub fn tell_all(&mut self, now: Now, out: &mut Out) {
        self.begin(out);
        self.dials.tell_all(now.since_start, &mut out.events);
    }

    /// Phones that are not in the new site any more, that have a new password, or that are of another
    /// kind now, are signed out and lose their calls, except those for help. If they came through a
    /// connection, it is closed, at once or when its call for help has ended.
    ///
    /// The exchange also ends those calls, but only the ones that it has heard of by then.
    pub fn site(&mut self, now: Now, site: Arc<Site>, out: &mut Out) {
        self.begin(out);
        let devices = self.auth.set_site(&site);
        self.is_rest = site.revision == 0;
        self.tend(now.since_start, out, |upkeep, cx| {
            upkeep.set_lines(&site.trunks, cx);
        });
        for line in self.upkeep.leaving() {
            self.gate.keep(For::SignOut(line), line);
        }
        self.places.set_lines(&site.trunks);
        self.gate.set_lines(&site.trunks, &self.places);
        lines::tell_who_waits(&site.trunks, &self.places);
        self.site = Arc::clone(&site);
        self.homes
            .set_site(false, |device| self.auth.desk_phone(device));
        for (device, _) in self.registrar.sign_out(&devices) {
            self.homes.signed_out(&device);
            out.events.push(unregistered(device));
        }
        let loses = |leg: &&Leg| {
            let is_ordinary = leg.is_open() && leg.id.lane == Lane::Ordinary;
            is_ordinary && leg.device().is_some_and(|device| devices.contains(device))
        };
        let lost: Vec<_> = self.legs.iter().filter(loses).map(|leg| leg.id).collect();
        for leg in lost {
            self.step_or(None, now.since_start, leg, out, |leg, cx| leg.sign_out(cx));
        }
        // Also of those that have not signed in yet. One that carries a call for help stays
        // until that has ended, or the call would lose its phone, and can do nothing else.
        for connection in self.connections.of(&devices) {
            let path = Path::App { connection };
            let is_for_help =
                |leg: &Leg| leg.is_open() && leg.id.lane == Lane::Emergency && leg.path == path;
            if self.legs.iter().any(is_for_help) {
                self.connections.stays_for_help(now.since_start, connection);
                continue;
            }
            out.close.push((connection, Closing::Over));
            self.connection_ended(now.since_start, connection, false, out);
        }
        self.forget_removed();
    }

    /// The same for a site that comes from the server and not from the disk. Only that one says for
    /// sure which phones there are, and which passwords are new. So only that one can end the home of
    /// a phone.
    pub fn site_from_server(&mut self, now: Now, site: Arc<Site>, out: &mut Out) {
        self.site(now, site, out);
        self.homes
            .set_site(true, |device| self.auth.desk_phone(device));
    }

    /// Whether this device is at home at this address. What it may do at emergency services is
    /// counted once for its home and once for all other addresses together. An app or a browser has
    /// no address that stays, so everything counts together for it.
    pub fn is_at_home(&self, device: &DeviceId, address: Where) -> bool {
        self.auth.is_app(device) || self.homes.is_at_home(device, address)
    }

    /// A device that is in no site any more can go on with a call for help, and has to keep to the
    /// limits like any other. That ends with its last leg. So does what a line that is gone has left
    /// to its calls.
    fn forget_removed(&mut self) {
        let has_leg = |device: &_| self.legs.iter().any(|leg| leg.device() == Some(device));
        self.auth.forget_removed(has_leg);
        let has_call = |path| self.legs.iter().any(|leg| leg.path == path);
        self.connections.forget(has_call);
        self.gate.forget(|whom| match whom {
            For::Leg(leg) => self.legs.has(leg),
            For::SignOut(line) => self.upkeep.leaving().any(|leaving| leaving == line),
        });
    }

    /// From now on only these are taken. All other ones are refused before anything is kept of them.
    pub fn take(&mut self, new_calls: NewCalls) {
        self.new_calls = new_calls;
    }

    /// How many legs of this lane there are, also those that only finish their last messages.
    pub fn legs(&self, lane: Lane) -> usize {
        self.legs.iter().filter(|leg| leg.id.lane == lane).count()
    }

    /// Whether a leg of this lane that has not ended has its other end there.
    pub fn has_open(&self, lane: Lane, path: Path) -> bool {
        let is_there = |leg: &Leg| leg.is_open() && leg.id.lane == lane && leg.path == path;
        self.legs.iter().any(is_there)
    }

    /// The legs that have not ended, those of emergency calls first.
    pub fn open(&self) -> Vec<LegId> {
        let open = self.legs.iter().filter(|leg| leg.is_open());
        let mut open: Vec<LegId> = open.map(|leg| leg.id).collect();
        open.sort_by_key(|leg| leg.lane);
        open
    }

    /// Whether phones on local networks can call for help without a sign-in, although the settings
    /// say that they cannot. That is so until there is a whole site.
    pub fn strangers_may_call_anyway(&self) -> bool {
        self.is_rest && !self.settings.emergency_without_sign_in
    }

    /// Who has sent the most to where they may not send anything, and at least how many packets.
    /// Not more than the status has room for.
    pub fn dropped(&self) -> Vec<(IpAddr, u32)> {
        self.gate.dropped()
    }

    /// Whether there is somebody at this address whom we know: a phone that is signed in, or the
    /// other end of an open leg. Of a line, that is only the server that was called, and not
    /// another machine of the provider that speaks in the call.
    ///
    /// What asks a phone whether it is still there goes to such addresses too. Such a packet begins
    /// with `OPTIONS `, and no other does.
    pub fn knows(&self, address: IpAddr) -> bool {
        self.registrar.knows(address) || self.legs.knows(address)
    }

    /// The addresses that `knows` has forgotten since this was last asked. The last phone there has
    /// signed out or moved, or the last open leg there has ended. What goes out to them in the same
    /// step is still for somebody whom we knew when it began.
    pub fn gone(&mut self) -> Vec<IpAddr> {
        let mut gone = self.registrar.gone();
        gone.append(&mut self.legs.gone());
        gone.retain(|address| !self.knows(*address));
        gone.into_iter().collect()
    }

    /// The phones that are signed in, for the status.
    pub fn phones(&self, now: Now) -> Vec<PhoneStatus> {
        let mut phones = self.registrar.phones(now);
        places::tell(&mut phones, |phone| {
            let (device, address) = (&phone.device, phone.address);
            self.homes.second_place(now.since_start, device, address)
        });
        phones
    }

    /// Where the phones are at home, to keep for a restart.
    pub fn homes(&self, now: Now) -> Vec<Home> {
        self.homes.to_keep(now.since_start)
    }

    /// These are the homes, also if they come late and a phone has signed in somewhere else by then.
    /// One that is not among them gets the place that `restore` has for it, so a file from before
    /// there were homes needs only that.
    pub fn restore_homes(&mut self, now: Now, kept: Vec<Home>) {
        for home in kept {
            let digest = self.auth.desk_phone(&home.device);
            self.homes.restore(now.since_start, home, digest);
        }
    }

    /// Everything to keep for a restart.
    pub fn registrations(&self, now: Now) -> Vec<Registration> {
        // Whoever has another password now was signed out with it.
        let signed_with = |device: &DeviceId| self.auth.signs_in_with(device);
        self.registrar.to_keep(now.since_start, signed_with)
    }

    /// What was kept can be old or damaged, so it is checked like something from outside. It counts
    /// only with the password that the phone has signed in with. A phone that has signed in since
    /// then knows better.
    pub fn restore(&mut self, now: Now, kept: Vec<Registration>, out: &mut Out) {
        self.begin(out);
        for kept in kept {
            let (device, address) = (kept.device.clone(), kept.address.ip());
            let signs_in_with = self.auth.signs_in_with(&device);
            let fits = signs_in_with.is_some() && kept.signed_with == signs_in_with;
            let is_ours = fits && self.gate.is_local(address);
            let (now, random) = (now.since_start, &mut *self.random);
            if let Some(digest) = self.auth.desk_phone(&device).filter(|_| is_ours) {
                let address = Where::Direct(address);
                self.homes.was_signed_in(now, &device, digest, address);
            }
            let contact = match is_ours {
                true => self.registrar.restore(now, kept, random),
                false => None,
            };
            let Some(contact) = contact else {
                let device = short(device.as_str());
                debug!(%device, "did not restore where a phone is");
                continue;
            };
            out.events.push(SignalEvent::Registered {
                device,
                contact,
                address,
            });
        }
    }

    pub fn due(&mut self, now: Now, out: &mut Out) {
        self.begin(out);
        let now = now.since_start;
        self.dials.due(now, &mut out.events);
        self.begin(out);
        for leg in self.legs.due(now) {
            let outside = self.outside(leg);
            self.step(now, leg, out, |leg, cx| leg.due(outside, cx));
        }
        self.expire(now, out);
        self.begin(out);
        for (device, path) in self.registrar.ask(now, self.settings.office, out) {
            self.legs.phone_is_late(&device, path);
        }
        // Whoever has just stopped replying may have stayed only because it did.
        self.expire(now, out);
        self.replies.forget(now);
        // If this breaks, nothing else has been left out.
        self.begin(out);
        self.tend(now, out, |upkeep, cx| upkeep.due(cx));
        self.begin(out);
        self.close_connections(now, out);
        self.begin(out);
        self.forget_removed();
    }

    /// Runs a step of the lines, which are signed in and asked.
    fn tend<T>(
        &mut self,
        now: Duration,
        out: &mut Out,
        step: impl FnOnce(&mut Upkeep, &mut Around<'_>) -> T,
    ) -> T {
        let cx = &mut Around {
            now,
            settings: &self.settings,
            places: &mut self.places,
            random: &mut *self.random,
            out,
        };
        step(&mut self.upkeep, cx)
    }

    /// How each line is, for the status. One that was not asked yet is missing.
    pub fn lines(&self) -> Vec<LineLook> {
        self.upkeep.look(&self.settings, &self.places)
    }

    /// No call comes in on any line from now on, and nothing signs in any more. Has to be called
    /// before the last packets go out.
    pub fn sign_lines_out(&mut self, now: Now, out: &mut Out) {
        self.begin(out);
        self.tend(now.since_start, out, |upkeep, cx| upkeep.stop(cx));
    }

    /// How many lines still wait to hear that they are signed out. Nobody has to wait for them for
    /// long: a provider forgets a line by itself.
    pub fn lines_leaving(&self) -> usize {
        self.upkeep.leaving().count()
    }

    // Some phones reply to a question in a call, and some only to one outside of it. So a phone in
    // a call gets both.

    fn ask_outside(&mut self, now: Duration, leg: LegId, out: &mut Out) {
        let leg = self.legs.get(leg);
        if let Some((device, path)) = leg.and_then(|leg| Some((leg.device()?, leg.path))) {
            let office = self.settings.office;
            self.registrar.ask_now(now, device, path, office, out);
        }
    }

    fn outside(&self, leg: LegId) -> Outside {
        let outside = |leg: &Leg| {
            let (device, since) = (leg.device()?, leg.asked_at);
            Some(self.registrar.outside(device, leg.path, since))
        };
        let leg = self.legs.get(leg);
        leg.and_then(outside).unwrap_or(Outside::Unknown)
    }

    fn expire(&mut self, now: Duration, out: &mut Out) {
        for (device, path) in self.registrar.expire(now) {
            self.homes.signed_out(&device);
            if let Some(unsaid) = self.ran_out.add(now) {
                let (name, address) = (short(device.as_str()), path.remote().map(display));
                info!(unsaid, device = %name, address, "a phone did not sign in again in time");
            }
            out.events.push(unregistered(device));
        }
    }

    /// When to call `due`, counted from the start.
    pub fn next_due(&self) -> Option<Duration> {
        let legs = self.legs.next_due();
        let (registrar, dials) = (self.registrar.next_due(), self.dials.next_due());
        let (replies, lines) = (self.replies.next_due(), self.upkeep.next_due());
        let connections = self.connections.next_due();
        let all = [legs, registrar, dials, replies, lines, connections];
        all.into_iter().flatten().min()
    }

    fn step(
        &mut self,
        now: Duration,
        id: LegId,
        out: &mut Out,
        step: impl FnOnce(&mut Leg, &mut Context<'_>),
    ) {
        self.step_or(Some(Out::default()), now, id, out, step);
    }

    /// If the step breaks, a connected call for help goes on as it was, and `instead` comes out.
    /// `None`: the step is there to end the call, so it ends all the same. `recover` says how.
    fn step_or(
        &mut self,
        instead: Option<Out>,
        now: Duration,
        id: LegId,
        out: &mut Out,
        step: impl FnOnce(&mut Leg, &mut Context<'_>),
    ) {
        let Some(mut leg) = self.legs.take(id) else {
            return;
        };
        let (spare, instead) = match instead {
            Some(instead) if id.lane == Lane::Emergency && leg.is_connected() => {
                (Some(leg.spare(now)), instead)
            }
            _ if leg.is_known() => (leg.last(), only(broken(id))),
            _ => (leg.last(), Out::default()),
        };
        self.begin_with(spare.map(|leg| (now, leg)), instead, out);
        let cx = &mut Context {
            now,
            us: self.settings.us(leg.reach, leg.path),
            random: &mut *self.random,
            out,
        };
        step(&mut leg, cx);
        leg.go_on(cx);
        #[cfg(any(test, feature = "faults"))]
        assert!(leg.faults == 0, "the fault that someone has dialled");
        self.legs.put(now, leg);
        self.begin(out);
    }

    /// An end that makes room for a call for help overtakes the order to call. That leg must not
    /// begin any more. No two legs have the same name, so it does not matter for how long it is
    /// kept here.
    fn remember_end(&mut self, leg: LegId) {
        if self.legs.has(leg) {
            return;
        }
        if self.ended_early.len() >= limits::ENDED_CALLS {
            self.ended_early.pop_front();
        }
        self.ended_early.push_back(leg);
    }

    /// In case a message about a leg got lost between the exchange and us. `theirs` are the legs
    /// that the exchange has in this lane.
    fn compare(&mut self, now: Duration, lane: Lane, theirs: &[LegId], out: &mut Out) {
        let theirs: BTreeSet<LegId> = theirs.iter().copied().collect();
        let mut unknown = Vec::new();
        for leg in self.legs.iter() {
            let is_old = leg.began.saturating_add(YOUNG) <= now;
            if leg.is_open() && is_old && leg.id.lane == lane && !theirs.contains(&leg.id) {
                unknown.push(leg.id);
            }
        }
        for leg in unknown {
            error!(?leg, "the exchange does not know this leg");
            self.step_or(None, now, leg, out, |leg, cx| leg.end(Cause::Broken, cx));
        }
        // One that is still finishing its messages has been reported already. And the end of one
        // that never began can have overtaken this.
        let is_missing = |leg: &LegId| !self.legs.has(*leg) && !self.ended_early.contains(leg);
        for leg in theirs.into_iter().filter(is_missing) {
            error!(?leg, "the exchange has a leg that is not here");
            out.events.push(broken(leg));
        }
    }

    fn next(&mut self) -> u64 {
        self.made = self.made.saturating_add(1);
        self.made
    }

    /// Nobody can guess it, and it never comes twice.
    fn new_tag(&mut self) -> Box<str> {
        let mut bytes = [0; 8];
        self.random.fill(&mut bytes);
        format!("{:016x}{:x}", u64::from_be_bytes(bytes), self.next()).into()
    }

    // What comes from phones, and from the other end of a line.

    fn request(&mut self, now: Duration, path: Path, request: &Request, out: &mut Out) {
        if path.is_of_a_line() && !self.is_heard_on_a_line(now, path, request) {
            return;
        }
        match request.method {
            // Whatever number it is for, so nothing that is there for phones that call for help can
            // be had from outside.
            Method::Invite if path.is_of_a_line() && request.to_tag.is_none() => {
                self.call_in(now, path, request, out);
            }
            Method::Ack => self.ack(now, path, request, out),
            Method::Cancel => self.cancel(now, path, request, out),
            Method::Register => self.register(now, path, request, out),
            _ if request.to_tag.is_some() => self.within_call(now, path, request, out),
            Method::Invite => self.invite(now, path, request, out),
            Method::Options => match self.wants_too_much(request) {
                Some(draft) => reply_to_stranger(path, &request.echo, draft, out),
                None => self.reply(200, path, request, out),
            },
            Method::Bye => self.reply(481, path, request, out),
            // Without a call there is nothing to transfer.
            Method::Refer if !path.is_of_a_line() => self.reply(403, path, request, out),
            Method::Refer | Method::Notify | Method::Other(_) => {
                self.reply(405, path, request, out);
            }
        }
    }

    /// A reply of which nothing is kept.
    fn reply(&self, code: u16, path: Path, request: &Request, out: &mut Out) {
        let mut draft = request.echo.reply(code, &self.auth.tag(&request.echo));
        if matches!(code, 200 | 405) {
            let allow = match path.is_of_a_line() {
                true => ALLOW,
                false => ALLOW_PHONES,
            };
            draft = draft.header("Allow", allow);
        }
        reply_to_stranger(path, &request.echo, draft, out);
    }

    /// Whether a packet comes from where the other end of this leg is. What names a call can be
    /// read by everyone on the way, so it proves nothing. A provider can have several machines, and
    /// all of them are in the networks of the line, and speak to its port.
    fn is_from_other_end(&self, leg: &Leg, path: Path) -> bool {
        if let Caller::Trunk(_) = leg.peer {
            return self.gate.is_other_end(leg.id, leg.path, path);
        }
        let is_here = |place: Path| place.sender() == path.sender();
        let home = leg.device().and_then(|it| self.registrar.find(it));
        is_here(leg.path) || home.is_some_and(|home| is_here(home.path))
    }

    /// Whether we go on with a request that a provider sends. What is about a call that is here, or
    /// has just ended, is always heard, and so is an `ACK`, because nobody replies to one. Phones
    /// sign in on another port, whatever a `REGISTER` says that it is about.
    fn is_heard_on_a_line(&mut self, now: Duration, path: Path, request: &Request) -> bool {
        let is_always_heard = match request.method {
            Method::Register => false,
            Method::Ack => true,
            _ => self.belongs_to_a_call(path, request),
        };
        let what = match request.method {
            Method::Register => Beside::SignIn,
            Method::Invite if request.to_tag.is_none() => Beside::Call,
            _ => Beside::Other,
        };
        is_always_heard || self.beside_calls.may_reply(now, path, what)
    }

    /// Whether this is about a call that is here, or has just ended. A `CANCEL` can say so by its
    /// branch alone.
    fn belongs_to_a_call(&self, path: Path, request: &Request) -> bool {
        let invite = Key::new(request, path);
        self.leg_of(path, request).is_some() || self.legs.by_invite(&invite).is_some()
    }

    fn leg_of(&self, path: Path, request: &Request) -> Option<&Leg> {
        let leg = self.legs.by_tag(request.to_tag.as_deref()?)?;
        (self.is_from_other_end(leg, path) && leg.is_theirs(request)).then_some(leg)
    }

    /// Where a leg was that is cut off, if its device speaks about it here, through another
    /// connection of its own. The front has seen there who it is, as it had at the one that
    /// ended. So the call goes on here, whether or not the device has signed in again.
    fn comes_back(&self, path: Path, request: &Request) -> Option<(DeviceId, Path)> {
        let leg = self.legs.by_tag(request.to_tag.as_deref()?)?;
        let here = self.connections.get(path)?;
        let is_its_own = leg.device() == Some(&here.device) && !self.connections.only_goes_on(path);
        let waits = leg.is_cut_off() && leg.is_open() && leg.is_theirs(request);
        (is_its_own && waits).then(|| (here.device.clone(), leg.path))
    }

    fn within_call(&mut self, now: Duration, path: Path, request: &Request, out: &mut Out) {
        if let Some((device, was_at)) = self.comes_back(path, request) {
            self.is_back_at(now, &device, (path, Some(was_at)), false, out);
        }
        let Some(leg) = self.leg_of(path, request) else {
            self.reply(481, path, request, out);
            return;
        };
        let (id, peer, not_now) = (leg.id, leg.peer.clone(), leg.not_now());
        let wish = match id.lane {
            Lane::Ordinary => Wish::Ordinary,
            Lane::Emergency => Wish::InCallForHelp,
        };
        let may_ask = request.method == Method::Bye
            || match &peer {
                Caller::Device(device) => self.auth.may_ask(now, device, wish),
                Caller::Stranger(WayIn::LocalNetwork | WayIn::Tls(_)) | Caller::Trunk(_) => {
                    self.legs.may_ask(now, id)
                }
            };
        if !may_ask {
            self.reply(not_now, path, request, out);
            return;
        }
        if let (Method::Refer, Lane::Ordinary, Caller::Device(device)) =
            (&request.method, id.lane, &peer)
        {
            self.refer(now, path, (id, device), request, out);
            return;
        }
        let request = &*as_wanted(request, id.lane);
        // With this answer, a phone goes on as before.
        let instead = (request.method != Method::Bye).then(|| {
            let mut instead = Out::default();
            self.reply(not_now, path, request, &mut instead);
            instead
        });
        self.step_or(instead, now, id, out, |leg, cx| {
            leg.request(path, request, cx);
        });
    }

    /// A phone wants to give its call to somebody else. That can cost money like a call that it
    /// begins, so it has to be signed like one.
    fn refer(
        &mut self,
        now: Duration,
        path: Path,
        (id, device): (LegId, &DeviceId),
        request: &Request,
        out: &mut Out,
    ) {
        let leg = self.legs.get(id);
        if leg.is_some_and(|leg| leg.has_referred_with(&Key::new(request, path))) {
            self.step(now, id, out, |leg, cx| leg.refer_came_again(path, cx));
            return;
        }
        if !leg.is_some_and(Leg::is_open) {
            self.reply(481, path, request, out);
            return;
        }
        let Some((sender, _)) = self.sign_in(now, path, request, false, out) else {
            return;
        };
        let transfer = match sender {
            Sender::Device(sender) if sender == *device => {
                self.transfer(now, path, (id, device), request)
            }
            Sender::Device(_) | Sender::Stranger(_) => Err(403),
        };
        // As for `ACK`: whoever goes on with this one knows what we have said to the other one.
        if let Ok(Transfer {
            joining: Some(other),
            ..
        }) = transfer
        {
            self.step(now, other, out, |leg, cx| {
                leg.knows_our_answer(cx);
            });
        }
        self.step(now, id, out, |leg, cx| {
            leg.refer(path, request, transfer, cx);
        });
    }

    /// The error is the code of the reply.
    fn transfer(
        &mut self,
        now: Duration,
        path: Path,
        (id, device): (LegId, &DeviceId),
        request: &Request,
    ) -> Result<Transfer, u16> {
        let refer = request.refer().map_err(|Bad| {
            self.unreadable(now, path, "a mistake in its Refer-To");
            400u16
        })?;
        // Only another call of the same phone, or it could listen to any that it knows the name of.
        let is_its = |leg: &&Leg| leg.id != id && leg.device() == Some(device);
        let joining = match &refer.replaces {
            Some(name) => Some(self.legs.named(name).filter(is_its).ok_or(403u16)?.id),
            None => None,
        };
        Ok(Transfer {
            to: refer.to.ok_or(403u16)?,
            joining,
            wants_news: refer.wants_news,
        })
    }

    fn ack(&mut self, now: Duration, path: Path, request: &Request, out: &mut Out) {
        if let Some(id) = self.leg_of(path, request).map(|leg| leg.id) {
            let request = &*as_wanted(request, id.lane);
            self.step(now, id, out, |leg, cx| {
                leg.answer_arrived(path, request, cx)
            });
        }
        if let Some(id) = self.legs.by_invite(&Key::new(request, path)) {
            self.step(now, id, out, |leg, _| leg.refusal_arrived());
        }
    }

    fn cancel(&mut self, now: Duration, path: Path, request: &Request, out: &mut Out) {
        match self.legs.by_invite(&Key::new(request, path)) {
            Some(id) => self.step(now, id, out, |leg, cx| leg.cancelled(path, request, cx)),
            None => self.reply(481, path, request, out),
        }
    }

    /// The reply to a request that we may take only if we know something that we do not know.
    fn wants_too_much(&self, request: &Request) -> Option<Draft> {
        let echo = &request.echo;
        match request.headers.list(Name::Require) {
            Err(Bad) => Some(echo.reply(400, &self.auth.tag(echo))),
            Ok(required) if required.is_empty() => None,
            Ok(required) => {
                let draft = echo.reply(420, &self.auth.tag(echo));
                Some(draft.header("Unsupported", required.join(", ")))
            }
        }
    }

    /// Asks for a signature. With a new challenge in place of a stale one, a phone tries again by
    /// itself.
    fn challenge(
        &mut self,
        now: Duration,
        path: Path,
        request: &Request,
        is_stale: bool,
        out: &mut Out,
    ) {
        let Some(whence) = self.connections.whence(path) else {
            return;
        };
        let challenge = self.auth.challenge(now, whence.ip(), is_stale);
        let echo = &request.echo;
        let draft = echo.reply(401, &self.auth.tag(echo));
        let draft = draft.header("WWW-Authenticate", challenge);
        reply_to_stranger(path, echo, draft, out);
    }

    /// `None` if the phone got a reply already, or gets none. Only a call for help can come from a
    /// stranger.
    fn sign_in(
        &mut self,
        now: Duration,
        path: Path,
        request: &Request,
        is_emergency: bool,
        out: &mut Out,
    ) -> Option<(Sender, Where)> {
        let address = self.connections.whence(path)?;
        let echo = &request.echo;
        // A call for help is worth a try, whatever else the phone wants from it.
        let refusal = self.wants_too_much(request).filter(|_| !is_emergency);
        if let Some(draft) = refusal {
            let required = request.headers.all(Name::Require).next();
            let required = clean(required.unwrap_or_default(), 40);
            self.unreadable(now, path, &format!("it requires {required}"));
            reply_to_stranger(path, echo, draft, out);
            return None;
        }
        let connected = self.connections.get(path).cloned();
        let begins = request.to_tag.is_none() || request.method == Method::Register;
        if self.connections.only_goes_on(path) && begins {
            // It only goes on with its call. Or a page that was replaced would take the place
            // back, and one whose device is gone would begin something new. A sign-in is
            // something new whatever its `To` says. A call for help hears that it has to go
            // another way, as everywhere else.
            let status = if is_emergency { 503 } else { 403 };
            self.reply(status, path, request, out);
            return None;
        }
        if let Some(page) = connected
            .as_ref()
            .filter(|it| it.kind == DeviceKind::Browser)
        {
            // Its ticket has said who it is, and there is nothing that it could sign with.
            if request.sender().as_ref() != Some(&page.device) {
                self.unreadable(now, path, "a page has another name in its From");
                self.reply(403, path, request, out);
                return None;
            }
            return Some((Sender::Device(page.device.clone()), address));
        }
        let (how, wish) = (connected.is_some(), is_emergency);
        let why = match self.auth.check(now, address.ip(), request, (how, wish)) {
            // With the password of another one, the key of this app would let that one in.
            Ok(device) if connected.is_some_and(|it| it.device != device) => {
                self.unreadable(now, path, "an app signs with the name of another one");
                self.reply(403, path, request, out);
                return None;
            }
            Ok(device) => {
                self.registrar.heard(now, &device, path, out);
                return Some((Sender::Device(device), address));
            }
            Err(why) => why,
        };
        // Where the front has seen somebody is never a local network, whatever it looks like.
        let is_local = !address.is_encrypted() && self.gate.may_be_a_phone(address.ip());
        match why {
            NotSignedIn::TooOften => {}
            NotSignedIn::Wrong(answer) | NotSignedIn::NoList(answer)
                if is_emergency && is_local =>
            {
                return Some((Sender::Stranger(answer), address));
            }
            NotSignedIn::NoList(_) => {
                if is_emergency && let Some(unsaid) = self.not_taken.add(now) {
                    let address = display(address.ip());
                    error!(
                        unsaid,
                        address,
                        "a call to emergency services was not taken: the engine knows of no phone \
                         that may sign in"
                    );
                }
                if let Some(unsaid) = self.no_list.add(now) {
                    error!(
                        unsaid,
                        "nobody can sign in, because the engine knows of no phone that may"
                    );
                }
                // After a refusal some phones wait for 20 minutes. Without a reply they ask again
                // soon, and once there is a list, that signs them in.
                if request.method != Method::Register {
                    self.reply(503, path, request, out);
                }
            }
            NotSignedIn::Unproven | NotSignedIn::Stale | NotSignedIn::Wrong(_) => {
                if request.method == Method::Register
                    && let Some(device) = registrar::named(request)
                {
                    let (call_id, cseq) = (&request.call_id, request.cseq);
                    self.homes.asked(&device, address, call_id, cseq);
                }
                self.challenge(now, path, request, why == NotSignedIn::Stale, out);
            }
        }
        None
    }

    /// Whether a phone on a local network can call for help without a sign-in.
    fn strangers_may_call(&self) -> bool {
        self.settings.emergency_without_sign_in || self.strangers_may_call_anyway()
    }

    fn register(&mut self, now: Duration, path: Path, request: &Request, out: &mut Out) {
        let key = Key::new(request, path);
        if let Some(reply) = self.replies.find(&key) {
            out.packets.push((path, reply.to_vec()));
            return;
        }
        let sender = self.sign_in(now, path, request, false, out);
        let Some((Sender::Device(device), address)) = sender else {
            return;
        };
        if !self.auth.may_ask(now, &device, Wish::Ordinary) {
            // Its signature still says that it is there.
            self.look_for_home(now, &device, address, request);
            self.reply(500, path, request, out);
            return;
        }
        let random = &mut *self.random;
        let at = (path, address);
        let mut change = self.registrar.register(now, &device, at, request, random);
        if let Ok(Change::Here { was_at, .. }) = &mut change
            && let Some(before) = self.connections.is_back(&device, &request.call_id)
        {
            was_at.get_or_insert(before);
        }
        self.look_for_home(now, &device, address, request);
        let code = change.as_ref().map_or_else(|(code, _)| *code, |_| 200);
        let contact = self.registrar.find(&device);
        let mut draft = request.echo.reply(code, &self.auth.tag(&request.echo));
        if let Some(contact) = contact.filter(|_| code == 200) {
            // Some phones read only one of the two.
            let (uri, seconds) = (&contact.uri, contact.seconds_left(now));
            draft = draft.header("Contact", format!("<{uri}>;expires={seconds}"));
            draft = draft.header("Expires", seconds);
        }
        let reply = draft.finish(None);
        out.packets.push((path, reply.clone()));
        match (change, contact.map(|contact| contact.id)) {
            (Ok(Change::Here { was_at, anew }), Some(contact)) => {
                self.is_back_at(now, &device, (path, was_at), anew, out);
                self.is_only_at(now, &device, path, out);
                let address = address.ip();
                out.events.push(SignalEvent::Registered {
                    device,
                    contact,
                    address,
                });
            }
            (Ok(Change::Gone), _) => out.events.push(unregistered(device)),
            (Ok(_), _) => {}
            (Err((code, why)), _) => {
                if let Some(unsaid) = self.cannot_register.add(now) {
                    let (device, address) = (short(device.as_str()), display(address.ip()));
                    info!(unsaid, %device, address, code, "a phone could not register: {why}");
                }
            }
        }
        // Last of all. Whoever gets this reply again would not be looked at again.
        self.replies.keep(now, key, reply);
    }

    /// The device is at this path now, and was at the other one, if that is known. What was cut
    /// off can have something to say, now that there is a way again.
    fn is_back_at(
        &mut self,
        now: Duration,
        device: &DeviceId,
        (path, was_at): (Path, Option<Path>),
        anew: bool,
        out: &mut Out,
    ) {
        let legs = self.legs.iter().filter(|leg| leg.device() == Some(device));
        let cut_off: Vec<_> = legs
            .filter(|leg| leg.is_cut_off())
            .map(|leg| leg.id)
            .collect();
        for leg in cut_off {
            self.step(now, leg, out, |leg, _| leg.phone_is_at(path, was_at, anew));
        }
        self.legs.phone_is_at(device, path, was_at, anew);
    }

    /// The device has signed a `REGISTER` at this address, whatever has come of it.
    fn look_for_home(
        &mut self,
        now: Duration,
        device: &DeviceId,
        address: Where,
        request: &Request,
    ) {
        let Some(digest) = self.auth.desk_phone(device) else {
            return;
        };
        let contact = self.registrar.find(device);
        let is_here = contact.is_some_and(|contact| contact.whence == address);
        if self.homes.signed(now, device, digest, address, is_here) {
            let device = short(device.as_str());
            info!(
                %device, address = %address.ip(),
                "a phone has not signed in at its old address for 30 days, so its home is this \
                 one now"
            );
        }
        let sign_in = (&*request.call_id, request.cseq);
        self.homes.saw(now, device, address, Some(sign_in));
    }

    fn invite(&mut self, now: Duration, path: Path, request: &Request, out: &mut Out) {
        if let Some(id) = self.legs.by_invite(&Key::new(request, path)) {
            self.step(now, id, out, |leg, cx| leg.came_again(path, cx));
            return;
        }
        let dialled = request.uri.user.as_deref().and_then(Dialled::parse);
        let is_emergency = request.uri.is_for_help();
        let lane = match is_emergency {
            true => Lane::Emergency,
            false => Lane::Ordinary,
        };
        let request = &*as_wanted(request, lane);
        let contact = match contact(request, path, lane) {
            Ok(contact) => contact,
            Err(why) => {
                self.unreadable(now, path, why);
                self.reply(400, path, request, out);
                return;
            }
        };
        let whom = match is_emergency {
            true => Whom::ForHelp,
            false => Whom::Phone,
        };
        let no_place = leg::code_for(Cause::Full, whom);
        if self.new_calls != NewCalls::All && !is_emergency {
            self.reply(no_place, path, request, out);
            return;
        }
        // If something breaks from here on, nothing is left of the call. The phone must not wait for
        // it.
        let mut instead = Out::default();
        let no = leg::code_for(Cause::Broken, whom);
        self.reply(no, path, request, &mut instead);
        self.begin_with(None, instead, out);
        let Some((sender, address)) = self.sign_in(now, path, request, is_emergency, out) else {
            return;
        };
        // That a phone is back is said only once, so it is said also if its call breaks.
        if let Some(begun) = &mut self.begun {
            begun.events = out.events.len();
        }
        let (from, is_at_home, answer) = match sender {
            Sender::Device(device) => {
                self.homes.saw(now, &device, address, None);
                // Far more than a person can dial.
                if !is_emergency && !self.auth.may_ask(now, &device, Wish::Ordinary) {
                    self.reply(500, path, request, out);
                    return;
                }
                let is_at_home = self.is_at_home(&device, address);
                (Caller::Device(device), is_at_home, None)
            }
            Sender::Stranger(answer) => {
                (Caller::Stranger(WayIn::LocalNetwork), false, Some(answer))
            }
        };
        let id = LegId {
            maker: Maker::Signalling,
            lane,
            n: self.next(),
        };
        let peer = from.clone();
        let whose = Whose::new(&from, address, is_at_home).filter(|_| is_emergency);
        let record = RecordId::generate(&mut *self.random);
        let dial = whose.as_ref();
        let dial = dial.map(|whose| self.dials.take(now, whose, answer));
        let dial = dial.unwrap_or(Dial::Taken);
        if dial == Dial::Again {
            self.challenge(now, path, request, true, out);
            return;
        }
        // The exchange writes down each call for help, also one that has to be refused here.
        let in_vain = whose.clone().zip(dialled.clone());
        let in_vain = in_vain.map(|(whose, dialled)| InVain {
            whose,
            dial,
            event: SignalEvent::InVain {
                record,
                from: from.clone(),
                address,
                is_at_home,
                dialled,
                count: 1,
            },
        });
        if let Some(begun) = &mut self.begun {
            begun.in_vain = in_vain.clone().map(|call| (now, call));
        }
        // The limits come first, so that the record stays short also for calls that nobody may make.
        let may_call = answer.is_none() || self.strangers_may_call();
        if dial != Dial::Taken || !may_call {
            let why = if may_call {
                self.reply(503, path, request, out);
                "there are too many within a second"
            } else {
                self.challenge(now, path, request, false, out);
                "it was not signed, and the settings want that"
            };
            if let Some(call) = in_vain {
                self.in_vain(now, why, call, out);
            }
            return;
        }
        let has_room = self.has_room(lane, whose.as_ref());
        #[cfg(any(test, feature = "faults"))]
        let faults = dialled.iter().filter(|it| it.as_str() == FAULT).count();
        let called = dialled.map(|dialled| SignalEvent::Called {
            leg: id,
            record,
            from,
            address,
            is_at_home,
            dialled,
            unknown: None,
            shown: None,
            sdp: request.content.sdp(),
        });
        let party = Party {
            id,
            record,
            tag: self.new_tag(),
            peer,
            path,
            reach: Reach::Inside,
        };
        let mut leg = Leg::received(now, party, request, &contact);
        leg.whose = whose;
        #[cfg(any(test, feature = "faults"))]
        {
            leg.faults = faults;
        }
        let cx = &mut Context {
            now,
            us: self.settings.us(leg.reach, path),
            random: &mut *self.random,
            out,
        };
        match called {
            None => leg.refuse(404, cx),
            Some(_) if !has_room => leg.refuse(no_place, cx),
            Some(_) if matches!(request.content, Content::Other(_)) => leg.refuse(415, cx),
            Some(called) => {
                leg.trying(cx);
                cx.out.events.push(called);
            }
        }
        self.legs.put(now, leg);
        if let Some(call) = in_vain.filter(|_| !has_room) {
            self.in_vain(now, "there is no room for it", call, out);
        }
    }

    /// A call for help that is not taken has an entry all the same, or is a number in one.
    fn in_vain(&mut self, now: Duration, why: &str, call: InVain, out: &mut Out) {
        // If this breaks, `recover` must not do it again.
        if let Some(begun) = &mut self.begun {
            begun.in_vain = None;
        }
        self.log_in_vain(now, why, &call.whose, &call.event);
        self.dials.in_vain(now, call, &mut out.events);
    }

    fn log_in_vain(&mut self, now: Duration, why: &str, whose: &Whose, event: &SignalEvent) {
        if let Some(unsaid) = self.not_taken.add(now) {
            let (device, gave_name) = match whose {
                Whose::Home(id) | Whose::Elsewhere(id) => (Some(short(id.as_str())), None),
                Whose::Local(_) => (None, None),
                Whose::Tls(given) => (None, Some(short(given.as_str()))),
            };
            let (device, gave_name) = (device.map(display), gave_name.map(display));
            let address = match event {
                SignalEvent::InVain { address, .. } => Some(display(address.ip())),
                _ => None,
            };
            error!(
                unsaid,
                device, gave_name, address, "a call to emergency services was not taken: {why}"
            );
        }
    }

    /// Whether one more leg fits. For help there are a few more than the exchange has places for, so
    /// that it can choose who gets one.
    fn has_room(&self, lane: Lane, whose: Option<&Whose>) -> bool {
        let most = match lane {
            Lane::Emergency => limits::EMERGENCY_LEGS,
            Lane::Ordinary => limits::LEGS,
        };
        let nobody_can_sign_in = self.auth.nobody_can_sign_in();
        let has_room = |whose| self.legs.have_room_for(whose, nobody_can_sign_in);
        self.legs.count_open(lane) < most && whose.is_none_or(has_room)
    }

    fn response(&mut self, now: Duration, path: Path, response: &Response, out: &mut Out) {
        let leg = tag_of_branch(&response.branch).and_then(|tag| self.legs.by_tag(tag));
        let leg = leg.filter(|leg| self.is_from_other_end(leg, path));
        if let Some(leg) = leg {
            let is_yes = (200..300).contains(&response.code);
            let answers = is_yes && response.method == Method::Invite;
            let (id, device) = (leg.id, leg.device().filter(|_| answers).cloned());
            let on_a_line = match leg.peer {
                Caller::Trunk(line) => leg.path.remote().map(|at| (line, at)),
                Caller::Device(_) | Caller::Stranger(_) => None,
            };
            let mut signed_call = None;
            self.step(now, id, out, |leg, cx| {
                leg.response(response, cx);
                signed_call = leg.signed_call.take().zip(leg.signer.clone());
            });
            // Emergency services can call back a phone that was silent. If it answers, it is there.
            if let Some(device) = device {
                self.registrar.heard(now, &device, path, out);
            }
            if let Some(((line, _), (what, signer))) = on_a_line.zip(signed_call) {
                self.tend(now, out, |upkeep, cx| {
                    upkeep.has_looked(line, &signer, what, cx);
                });
            }
            // Whatever it says, somebody is there.
            if let Some((line, at)) = on_a_line
                && self.places.has_replied(now, line, at)
            {
                self.upkeep.heard(now, line, out);
            }
        } else if !self.registrar.replied(now, path, response, out)
            && !self.tend(now, out, |upkeep, cx| upkeep.replied(path, response, cx))
        {
            debug!(?path, "dropped a response that nobody waits for");
        }
    }

    // What the exchange wants.

    fn call(
        &mut self,
        now: Duration,
        (id, device): (LegId, DeviceId),
        shown: &Shown,
        (record, call, may_be_help): (RecordId, Option<CallId>, bool),
        sdp: &Sdp,
        out: &mut Out,
    ) {
        self.begin_with(None, only(broken(id)), out);
        let Some(contact) = self.registrar.find(&device) else {
            // The phone has left since the exchange looked.
            out.events.push(unavailable(id));
            return;
        };
        // If emergency services may be calling back, it is worth a try all the same.
        if contact.is_silent() && !may_be_help {
            out.events.push(unavailable(id));
            return;
        }
        let (target, path) = (contact.uri.clone(), contact.path);
        let reach = Reach::Inside;
        let us = self.settings.us(reach, path);
        let host = us.host();
        let to = format!("<sip:{device}@{host}>");
        let party = Party {
            id,
            record,
            tag: self.new_tag(),
            peer: Caller::Device(device),
            path,
            reach,
        };
        let expires = limits::PHONE_RINGS_AT_MOST.as_secs().to_string();
        let mut more = vec![("Expires", expires)];
        more.extend(call.map(|call| ("X-PBX-Call-ID", call.expose())));
        let call = NewCall {
            party,
            call_id: format!("{}@{host}", self.new_tag()).into(),
            target,
            from: caller(shown, &host),
            to,
            more,
            sdp,
            signer: None,
        };
        self.begin_call(now, us, call, out);
    }

    /// A line that is not there or that cannot be called yet refuses at once, so that the next one
    /// has its turn. The code is 0 then, because the provider has said nothing.
    fn call_line(
        &mut self,
        now: Duration,
        (id, record): (LegId, RecordId),
        (trunk, number): (TrunkId, &ToSend),
        shown: &Shown,
        sdp: &Sdp,
        out: &mut Out,
    ) {
        self.begin_with(None, only(broken(id)), out);
        let site = Arc::clone(&self.site);
        let Some(line) = site.trunks.iter().find(|line| line.id == trunk) else {
            self.cannot_call(now, trunk, "it is not in the site");
            out.events.push(unavailable(id));
            return;
        };
        let path = match self.places.path(line, id.lane) {
            Ok(_) if id.lane == Lane::Ordinary && !self.upkeep.takes_calls(now, trunk) => {
                debug!(%trunk, "a line whose provider refuses our name and password");
                out.events.push(unavailable(id));
                return;
            }
            Ok(path) => path,
            Err(why) => {
                // `tell_who_waits` has said it to everybody.
                debug!(%trunk, why, "a line that cannot be called yet");
                out.events.push(unavailable(id));
                return;
            }
        };
        // Nothing with a signature leaves the networks of the line. A call for help may go to an
        // address outside of them, and goes without one: if somebody there wants it signed, that
        // counts as a no, and the next line has its turn.
        let remote = path.remote();
        let is_listed =
            remote.is_some_and(|at| line.networks.iter().any(|net| net.contains(at.ip())));
        let reach = lines::reach(line);
        let us = self.settings.us(reach, path);
        let host = us.host();
        let words = lines::words(line, number, shown, &host);
        let party = Party {
            id,
            record,
            tag: self.new_tag(),
            peer: Caller::Trunk(trunk),
            path,
            reach,
        };
        let mut call = NewCall {
            party,
            call_id: format!("{}@{host}", self.new_tag()).into(),
            target: words.target.into(),
            from: words.from,
            to: words.to,
            more: words.more,
            sdp,
            signer: self.upkeep.signer(trunk).filter(|_| is_listed),
        };
        if call.bytes(us) > limits::OWN_REQUEST_BYTES - limits::SIGNATURE_BYTES {
            call.from = words.nameless;
        }
        // One for help goes out all the same. Most networks carry it, if need be in two pieces.
        let is_for_help = matches!(number, ToSend::Emergency(_));
        if !is_for_help && call.bytes(us) > limits::OWN_REQUEST_BYTES {
            self.cannot_call(now, trunk, "the message would be too long");
            out.events.push(unavailable(id));
            return;
        }
        self.gate.keep(For::Leg(id), trunk);
        self.begin_call(now, us, call, out);
    }

    fn cannot_call(&mut self, now: Duration, line: TrunkId, why: &str) {
        if let Some(unsaid) = self.cannot_call.add(now) {
            error!(unsaid, %line, "a call cannot go out on this phone line: {why}");
        }
    }

    fn begin_call(&mut self, now: Duration, us: Us, call: NewCall<'_>, out: &mut Out) {
        let cx = &mut Context {
            now,
            us,
            random: &mut *self.random,
            out,
        };
        let leg = Leg::call(call, cx);
        self.legs.put(now, leg);
    }
}

/// Nobody who calls for help is refused for what else is in the message.
fn as_wanted(request: &Request, lane: Lane) -> Cow<'_, Request> {
    match lane {
        Lane::Ordinary => Cow::Borrowed(request),
        Lane::Emergency => Cow::Owned(request.plain()),
    }
}

/// Where the later requests of a call are addressed to. For a call for help there is always a
/// place: the one that it comes from. The error says what is wrong.
fn contact(request: &Request, path: Path, lane: Lane) -> Result<String, &'static str> {
    if lane == Lane::Ordinary {
        return request.contact().map(str::to_owned);
    }
    let contact = request.any_contact().map(str::to_owned);
    Ok(contact.unwrap_or_else(|| match path.remote() {
        Some(here) => format!("sip:{here}"),
        // Whatever stands there, it goes through the connection.
        None => "sip:there.invalid;transport=ws".to_owned(),
    }))
}

/// Nothing is kept of it, and it is never repeated.
fn reply_to_stranger(path: Path, echo: &Echo, draft: Draft, out: &mut Out) {
    let reply = draft.finish(None);
    if echo.is_worth(&reply) {
        out.packets.push((path, reply));
    } else {
        debug!(
            ?path,
            "the reply would be too long for such a short request"
        );
    }
}

fn only(event: SignalEvent) -> Out {
    Out {
        events: vec![event],
        ..Out::default()
    }
}

fn broken(leg: LegId) -> SignalEvent {
    let why = Gone::Broken;
    SignalEvent::Gone { leg, why }
}

fn unregistered(device: DeviceId) -> SignalEvent {
    SignalEvent::Unregistered { device }
}

fn unavailable(leg: LegId) -> SignalEvent {
    let (code, why) = (0, Refusal::Unavailable);
    SignalEvent::Refused { leg, code, why }
}

/// The value of `From`, without a tag. A hidden caller looks as RFC 3323 says.
fn caller(shown: &Shown, host: &str) -> String {
    let address = match &shown.number {
        None => "sip:anonymous@anonymous.invalid".to_owned(),
        Some(number) => format!("sip:{}@{host}", escaped(number)),
    };
    let name = shown.name.as_deref();
    let name = name.or(shown.number.is_none().then_some("Anonymous"));
    match name {
        None => format!("<{address}>"),
        Some(name) => format!("\"{}\" <{address}>", quoted(name)),
    }
}

/// For the user part of an address.
fn escaped(user: &str) -> String {
    let is_plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.!~*'()+".contains(&b);
    let escape = |b: u8| match is_plain(b) {
        true => char::from(b).to_string(),
        false => format!("%{b:02X}"),
    };
    user.bytes().map(escape).collect()
}

/// For the inside of quotes.
fn quoted(name: &str) -> String {
    let mut text = String::new();
    for c in name.chars().filter(|c| !c.is_control()) {
        if matches!(c, '"' | '\\') {
            text.push('\\');
        }
        text.push(c);
    }
    text
}

#[cfg(test)]
mod tests;
