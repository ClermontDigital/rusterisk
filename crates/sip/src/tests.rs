//! Whole calls in fake time. The phones here write and read messages with code of their own, so a
//! mistake in `message` cannot hide itself.

mod asking;
mod calls;
mod calls_in;
mod connections;
mod help;
mod home;
mod hostile;
mod known;
mod lines;
mod log;
mod no_list;
mod odd;
mod places;
mod ports;
mod registering;
mod room;
mod rounds;
mod signed;
mod signing_in;
mod strangers;
mod transfer;
mod unread;
mod upkeep;
mod whereabouts;

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt::Debug,
    net::IpAddr,
    sync::{Arc, Mutex, Once},
    time::Duration,
};

use link::{Device, Extension, PhoneStatus, Site};
use md5::{Digest, Md5};
use types::{
    Cause, ContactId, DatabaseId, Destination, DeviceId, DeviceKind, DigestSum, DisplayName,
    ExtensionId, ExtensionNumber, FullNumber, Gone, Lane, LegId, Maker, Now, Random, RecordId,
    Repeatable, Sdp, Secret, Shown, SignalEvent, SignalOrder, SipDigest, Timestamp, TrunkId,
    TrunkState, WayIn, Where,
};

use crate::{Closing, NewCalls, Out, Path, Settings, Sip};

const OFFICE: &str = "192.168.1.2:5060";
const ANNA: &str = "d00000000000000a1";
const BEN: &str = "d00000000000000b2";
/// What the log says of both.
const SHORT: &str = "d000... ";
const ANNA_AT: &str = "192.168.1.11:5060";
const BEN_AT: &str = "192.168.1.12:5060";
const OFFER: &str = "v=0\r\no=anna 1 1 IN IP4 192.168.1.11\r\n";
const ANSWER: &str = "v=0\r\no=ben 1 1 IN IP4 192.168.1.12\r\n";

/// Such as `192.168.1.11:5060`, or `1/203.0.113.10:5060` for the other end of the first line, or
/// `app/9` for a connection.
fn path(address: &str) -> Path {
    let (socket, remote) = address.split_once('/').unwrap_or(("0", address));
    if socket == "app" {
        let connection = remote.parse().unwrap();
        return Path::App { connection };
    }
    Path::Udp {
        socket: socket.parse().unwrap(),
        remote: remote.parse().unwrap(),
    }
}

fn address(path: Path) -> Option<IpAddr> {
    path.remote().map(|remote| remote.ip().to_canonical())
}

/// Whoever is there on a local network, with a port or without.
fn direct(address: &str) -> Where {
    let host = address.split(':').next().unwrap();
    Where::Direct(host.parse().unwrap())
}

fn sdp(text: &str) -> Sdp {
    Sdp::new(text).unwrap()
}

fn site(devices: &[(&str, &str)]) -> Arc<Site> {
    let mut ids = Repeatable::new(2);
    let extension = |(place, (id, password)): (usize, &(&str, &str))| {
        let id = DeviceId::parse(id).unwrap();
        let number = ExtensionNumber::parse(&(101 + place).to_string()).unwrap();
        Extension {
            id: ExtensionId::generate(&mut ids),
            name: DisplayName::from(&number),
            number,
            devices: vec![Device {
                digest: Some(SipDigest::new(&id, &Secret::parse(password).unwrap())),
                id,
                kind: DeviceKind::Desk,
                connection_key: None,
                can_wake: false,
                office: None,
            }],
            takes_messages: false,
            shows: None,
            minutes_a_day: None,
            seconds: 30,
            then: None,
            away: false,
        }
    };
    Arc::new(Site {
        revision: 1,
        extensions: devices.iter().enumerate().map(extension).collect(),
        ..Site::empty(DatabaseId::generate(&mut Repeatable::new(1)))
    })
}

/// What is kept with the place of a phone that has this password.
fn signed_with(id: &str, password: &str) -> Option<DigestSum> {
    let password = Secret::parse(password).unwrap();
    let digest = SipDigest::new(&DeviceId::parse(id).unwrap(), &password);
    Some(DigestSum::of(&digest))
}

/// A message that a phone got.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Got {
    text: String,
}

impl Got {
    fn start(&self) -> &str {
        self.text.split("\r\n").next().unwrap()
    }

    /// The number of a reply, or the method of a request.
    fn what(&self) -> &str {
        let mut words = self.start().split(' ');
        match words.next().unwrap() {
            "SIP/2.0" => words.next().unwrap(),
            method => method,
        }
    }

    fn all(&self, name: &str) -> Vec<&str> {
        let head = self.text.split("\r\n\r\n").next().unwrap();
        let lines = head.split("\r\n").skip(1);
        let lines = lines.map(|line| line.split_once(": ").expect("a header"));
        lines.filter(|(n, _)| *n == name).map(|(_, v)| v).collect()
    }

    fn header(&self, name: &str) -> &str {
        let all = self.all(name);
        assert_eq!(all.len(), 1, "{name} in {}", self.text);
        all[0]
    }

    fn body(&self) -> &str {
        let (_, body) = self.text.split_once("\r\n\r\n").unwrap();
        assert_eq!(self.header("Content-Length"), body.len().to_string());
        body
    }

    fn tag(&self, name: &str) -> &str {
        let (_, tag) = self.header(name).split_once(";tag=").expect("a tag");
        tag.split(';').next().unwrap()
    }

    /// Whether this is what each phone is asked every 30 seconds. It belongs to no call.
    fn is_question(&self) -> bool {
        self.what() == "OPTIONS" && !self.header("To").contains(";tag=")
    }

    /// What this phone says to a request, with its own tag.
    fn reply(&self, status: &str, tag: &str, body: &str) -> String {
        let mut text = format!("SIP/2.0 {status}\r\n");
        for name in ["Via", "From", "Call-ID", "CSeq"] {
            for value in self.all(name) {
                text += &format!("{name}: {value}\r\n");
            }
        }
        let to = self.header("To");
        let tag = match to.contains(";tag=") || tag.is_empty() {
            true => String::new(),
            false => format!(";tag={tag}"),
        };
        text += &format!("To: {to}{tag}\r\nContact: <sip:ben@{BEN_AT}>\r\n");
        text + &with_body(body)
    }
}

fn with_body(body: &str) -> String {
    let kind = match body {
        "" => "",
        _ => "Content-Type: application/sdp\r\n",
    };
    format!("{kind}Content-Length: {}\r\n\r\n{body}", body.len())
}

struct World {
    sip: Sip,
    now: Duration,
    packets: VecDeque<(Path, Got)>,
    events: VecDeque<SignalEvent>,
    /// The legs from which something has come back. Each call to a phone says so, and only `hears`
    /// looks at that.
    tried: Vec<LegId>,
    /// When a phone is asked whether it is there, it says yes, and no test sees anything of that.
    /// Only those that are about it turn this off.
    phones_say_yes: bool,
    /// Every address that a packet has come from or has gone to.
    seen: BTreeSet<IpAddr>,
    /// Where there was somebody after the last step.
    there: BTreeSet<IpAddr>,
    /// What was heard of each line, and when. Only the tests that are about it look at this.
    states: Vec<(Duration, TrunkId, TrunkState)>,
    /// The last of those for each line that is still the same one.
    told: BTreeMap<TrunkId, TrunkState>,
    /// When a small packet went to a line, which only keeps a way open.
    small: Vec<(Duration, Path)>,
    /// What `Sip::gone` has said so far.
    gone: Vec<IpAddr>,
    /// The connections that have to be closed.
    closed: Vec<(u64, Closing)>,
}

impl World {
    fn new() -> Self {
        Self::with(site(&[(ANNA, "anna's"), (BEN, "ben's")]))
    }

    /// No line signs in here, but each of them is asked whether it is there.
    fn with(site: Arc<Site>) -> Self {
        Self::made_of(site, false, Box::new(Repeatable::new(7)))
    }

    fn made_of(site: Arc<Site>, signs_in: bool, random: Box<dyn Random>) -> Self {
        watch_the_log();
        let settings = Settings {
            office: OFFICE.parse().unwrap(),
            local: vec!["192.168.0.0/16".parse().unwrap()],
            public: None,
            emergency_without_sign_in: true,
            signs_in,
        };
        let mut world = Self {
            sip: Sip::new(settings, site, random),
            now: Duration::from_secs(1000),
            packets: VecDeque::new(),
            events: VecDeque::new(),
            tried: Vec::new(),
            phones_say_yes: true,
            seen: BTreeSet::new(),
            there: BTreeSet::new(),
            states: Vec::new(),
            told: BTreeMap::new(),
            small: Vec::new(),
            gone: Vec::new(),
            closed: Vec::new(),
        };
        // The engine does so as well, because something is due from the start on.
        world.act(|sip, now, out| sip.due(now, out));
        world
    }

    fn is_reached_at(&mut self, address: Option<IpAddr>) {
        self.act(|sip, now, _| sip.public(now, address));
    }

    fn moment(&self) -> Now {
        Now {
            since_start: self.now,
            wall: Timestamp::UNIX_EPOCH.checked_add(self.now).unwrap(),
        }
    }

    /// What the status says.
    fn phones(&self) -> Vec<PhoneStatus> {
        self.sip.phones(self.moment())
    }

    fn act(&mut self, act: impl FnOnce(&mut Sip, Now, &mut Out)) {
        let (now, mut out) = (self.moment(), Out::default());
        act(&mut self.sip, now, &mut out);
        self.closed.extend(out.close);
        let mut questions = Vec::new();
        for (path, bytes) in out.packets {
            let text = String::from_utf8(bytes).unwrap();
            let head = text.split("\r\n\r\n").next().unwrap();
            if path.is_of_a_line() && text == "\r\n\r\n" {
                self.small.push((self.now, path));
                continue;
            }
            let is_whole = !head.replace("\r\n", "").contains(['\r', '\n']);
            assert!(is_whole, "half an end of a line in {text:?}");
            let got = Got { text };
            self.seen.extend(address(path));
            if path.is_of_a_line() {
                assert_eq!(lines::unfit(&self.sip.site, &got), None, "{}", got.text);
            }
            match self.phones_say_yes && got.is_question() {
                true => questions.push((path, got)),
                false => self.packets.push_back((path, got)),
            }
        }
        for event in out.events {
            self.hears(event);
        }
        // A line that is somebody else now begins anew, and what the status says was told.
        let lines = self.sip.lines();
        self.told
            .retain(|line, _| lines.iter().any(|look| look.line == *line));
        for look in lines {
            assert_eq!(self.told.get(&look.line), Some(&look.state), "{look:?}");
        }
        let begun = self.sip.begun.as_ref();
        assert!(begun.is_none_or(|begun| begun.spare.is_none()));
        let next = self.sip.next_due();
        assert!(next.is_none_or(|next| next > self.now), "it would spin");
        self.knows_whoever_is_there();
        for (path, question) in questions {
            self.receive(path, &question.reply("200 OK", "here", ""));
        }
    }

    /// Counts them anew. With a whole office that takes too long.
    fn knows_whoever_is_there(&mut self) {
        if self.seen.len() > 20 {
            return;
        }
        let open = self.sip.legs.iter().filter(|leg| leg.is_open());
        let mut there: BTreeSet<IpAddr> = open.filter_map(|leg| address(leg.path)).collect();
        // A connection has no address that packets go to.
        let phones = self.phones();
        let phones = phones.iter().filter(|phone| !phone.address.is_encrypted());
        there.extend(phones.map(|phone| phone.address.ip()));
        for address in &self.seen {
            let is_there = there.contains(address);
            assert_eq!(self.sip.knows(*address), is_there, "{address}");
        }
        let gone = self.sip.gone();
        assert!(gone.iter().all(|address| !there.contains(address)));
        for address in self.there.difference(&there) {
            assert!(gone.contains(address), "{address}");
        }
        self.gone.extend(gone);
        self.there = there;
    }

    /// `Trying` comes once, and before what the first reply means.
    fn hears(&mut self, event: SignalEvent) {
        match &event {
            SignalEvent::Trying { leg } => {
                assert!(!self.tried.contains(leg), "{leg:?} was heard before");
                self.tried.push(*leg);
                return;
            }
            SignalEvent::Rings { leg, .. }
            | SignalEvent::Answered { leg, .. }
            | SignalEvent::Refused { leg, code: 1.., .. } => {
                assert!(self.tried.contains(leg), "a reply before {leg:?} was heard");
            }
            SignalEvent::Called { from, address, .. }
            | SignalEvent::InVain { from, address, .. } => {
                // Both say by which way somebody has come.
                let is_over_tls = match from {
                    types::Caller::Stranger(WayIn::LocalNetwork) => false,
                    types::Caller::Stranger(WayIn::Tls(_)) => true,
                    types::Caller::Device(_) | types::Caller::Trunk(_) => address.is_encrypted(),
                };
                assert_eq!(address.is_encrypted(), is_over_tls, "{from:?} {address:?}");
            }
            SignalEvent::Trunk { trunk, state } => {
                let before = self.told.insert(*trunk, *state);
                assert_ne!(before, Some(*state), "{trunk:?} was that already");
                self.states.push((self.now, *trunk, *state));
                return;
            }
            _ => {}
        }
        self.events.push_back(event);
    }

    fn receive(&mut self, from: Path, message: &str) {
        self.seen.extend(address(from));
        self.act(|sip, now, out| sip.received(now, from, message.as_bytes(), out));
    }

    fn send(&mut self, from: &str, message: &str) {
        self.receive(path(from), message);
    }

    fn order(&mut self, order: SignalOrder) {
        if let SignalOrder::Call { leg, .. } = order {
            self.tried.retain(|tried| *tried != leg);
        }
        self.act(|sip, now, out| sip.order(now, order, out));
    }

    fn end(&mut self, leg: LegId, why: Cause) {
        self.order(SignalOrder::End { leg, why });
    }

    /// Goes from one timer to the next, as the engine does.
    fn wait(&mut self, seconds: f64) {
        self.wait_with_delay(seconds, 0.0);
    }

    /// The engine is busy, so every timer comes this much later.
    fn wait_with_delay(&mut self, seconds: f64, delay: f64) {
        let end = self.now + Duration::from_secs_f64(seconds);
        while let Some(next) = self.sip.next_due().filter(|next| *next <= end) {
            self.now = next + Duration::from_secs_f64(delay);
            self.act(|sip, now, out| sip.due(now, out));
        }
        self.now = end;
    }

    /// Everything that went out since the last time, all of it to this address.
    #[track_caller]
    fn got(&mut self, at: &str) -> Vec<Got> {
        let packets = self.packets.drain(..);
        let to = path(at);
        let got = packets.map(|(path, got)| {
            assert_eq!(path, to, "{}", got.text);
            got
        });
        got.collect()
    }

    /// The one message that went out since the last time.
    #[track_caller]
    fn got_one(&mut self, at: &str, what: &str) -> Got {
        let mut got = self.got(at);
        let all: Vec<&str> = got.iter().map(Got::what).collect();
        assert_eq!(all, [what]);
        got.remove(0)
    }

    #[track_caller]
    fn got_all(&mut self, at: &str, what: &[&str]) -> Vec<Got> {
        let got = self.got(at);
        let all: Vec<&str> = got.iter().map(Got::what).collect();
        assert_eq!(all, what);
        got
    }

    #[track_caller]
    fn nothing_went_out(&mut self) {
        assert_eq!(self.closed, []);
        assert_eq!(self.packets.drain(..).collect::<Vec<_>>(), []);
    }

    #[track_caller]
    fn event(&mut self) -> SignalEvent {
        let event = self.events.pop_front().expect("an event");
        assert_eq!(self.events, [], "one at a time");
        event
    }

    #[track_caller]
    fn events(&mut self, expected: &[SignalEvent]) {
        let events: Vec<SignalEvent> = self.events.drain(..).collect();
        assert_eq!(events, expected);
    }

    #[track_caller]
    fn no_event(&mut self) {
        assert_eq!(self.events, []);
    }

    /// Waits and gives the times at which something was sent to this address, and what.
    #[track_caller]
    fn repeats(&mut self, seconds: f64, at: &str) -> Vec<(f64, String)> {
        let (start, end) = (self.now, self.now + Duration::from_secs_f64(seconds));
        let mut times = Vec::new();
        while let Some(next) = self.sip.next_due().filter(|next| *next <= end) {
            self.now = next;
            self.act(|sip, now, out| sip.due(now, out));
            let after = (self.now - start).as_secs_f64();
            times.extend(self.got(at).iter().map(|got| (after, got.what().into())));
        }
        self.now = end;
        times
    }

    /// How many legs there are: ordinary ones, and calls for help.
    fn legs(&self) -> [usize; 2] {
        [Lane::Ordinary, Lane::Emergency].map(|lane| self.sip.legs(lane))
    }

    /// Whether nothing is left of any call.
    #[track_caller]
    fn no_leg_is_left(&self) {
        assert_eq!(
            format!("{:?}", self.sip.legs),
            format!("{:?}", crate::legs::Legs::default())
        );
        assert_eq!(self.legs(), [0, 0]);
    }
}

/// A phone that follows the rules.
struct Phone {
    id: &'static str,
    password: &'static str,
    /// Used in place of what follows from the password.
    digest: Option<&'static str>,
    /// Where it listens.
    at: String,
    /// Where it sends from, if that is another port. Then it does not ask for `rport`.
    sends_from: Option<String>,
    /// How often it was switched on.
    starts: u32,
    /// Counts what it has sent, so that nothing looks the same twice.
    n: u32,
    /// The challenge that it answers, and how often it has.
    nonce: String,
    count: u32,
}

impl Phone {
    fn new(id: &'static str, password: &'static str, at: &str) -> Self {
        Self {
            id,
            password,
            digest: None,
            at: at.into(),
            sends_from: None,
            starts: 1,
            n: 0,
            nonce: String::new(),
            count: 0,
        }
    }

    fn anna() -> Self {
        Self::new(ANNA, "anna's", ANNA_AT)
    }

    fn ben() -> Self {
        Self::new(BEN, "ben's", BEN_AT)
    }

    fn authorization(&mut self, method: &str, uri: &str) -> String {
        if self.nonce.is_empty() {
            return String::new();
        }
        self.count += 1;
        let (id, nonce, count) = (self.id, &self.nonce, self.count);
        let md5 = |text: String| -> String {
            let digest = Md5::digest(text);
            digest.iter().map(|byte| format!("{byte:02x}")).collect()
        };
        let secret = match self.digest {
            Some(digest) => digest.to_owned(),
            None => md5(format!("{id}:rusterisk:{}", self.password)),
        };
        let what = md5(format!("{method}:{uri}"));
        let response = md5(format!("{secret}:{nonce}:{count:08x}:c0:auth:{what}"));
        format!(
            "Authorization: Digest username=\"{id}\", realm=\"rusterisk\", nonce=\"{nonce}\", \
             uri=\"{uri}\", response=\"{response}\", algorithm=MD5, cnonce=\"c0\", qop=auth, \
             nc={count:08x}\r\n"
        )
    }

    /// A request that begins something. `more` is headers with their line ends, and a body.
    fn request(&mut self, method: &str, uri: &str, to: &str, more: &str) -> String {
        self.n += 1;
        let (id, at, n) = (self.id, self.at.clone(), self.n);
        let authorization = self.authorization(method, uri);
        let rport = if self.sends_from.is_none() {
            ";rport"
        } else {
            ""
        };
        // Phones use one name for all their registrations, until they are switched off.
        let call_id = match method {
            "REGISTER" => format!("registrations-of-{id}-{}", self.starts),
            _ => format!("{n}@{at}"),
        };
        let more = match more.contains("\r\n\r\n") {
            true => more.to_owned(),
            false => format!("{more}Content-Length: 0\r\n\r\n"),
        };
        format!(
            "{method} {uri} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {at}{rport};branch=z9hG4bK{id}.{n}\r\n\
             Max-Forwards: 70\r\n\
             From: \"A phone\" <sip:{id}@192.168.1.2>;tag=from{n}\r\n\
             To: {to}\r\n\
             Call-ID: {call_id}\r\n\
             CSeq: {n} {method}\r\n\
             {authorization}{more}"
        )
    }

    /// Sends a request and answers the challenge. Gives the request that had the answer.
    fn signed(
        &mut self,
        world: &mut World,
        method: &str,
        uri: &str,
        to: &str,
        more: &str,
    ) -> String {
        let at = self.at.clone();
        let from = self.sends_from.as_ref().unwrap_or(&at).clone();
        if self.nonce.is_empty() {
            let request = self.request(method, uri, to, more);
            world.send(&from, &request);
            let challenge = world.got_one(&at, "401");
            self.take_challenge(&challenge);
        }
        let request = self.request(method, uri, to, more);
        world.send(&from, &request);
        request
    }

    fn take_challenge(&mut self, challenge: &Got) {
        let header = challenge.header("WWW-Authenticate");
        let (_, nonce) = header.split_once("nonce=\"").unwrap();
        self.nonce = nonce.split('"').next().unwrap().into();
        self.count = 0;
    }

    fn register(&mut self, world: &mut World) -> ContactId {
        let (to, contact) = (
            format!("<sip:{}@192.168.1.2>", self.id),
            format!("Contact: <sip:{}@{};x=y>\r\n", self.id, self.at),
        );
        self.signed(world, "REGISTER", "sip:192.168.1.2", &to, &contact);
        let at = self.at.clone();
        world.got_one(&at, "200");
        match world.event() {
            SignalEvent::Registered {
                device,
                contact,
                address,
            } => {
                assert_eq!(device.as_str(), self.id);
                assert_eq!(direct(&at).ip(), address);
                contact
            }
            other => panic!("{other:?}"),
        }
    }

    /// Calls a number and gives the request that was let in.
    fn invite(&mut self, world: &mut World, number: &str) -> String {
        let uri = format!("sip:{number}@192.168.1.2");
        let contact = format!("Contact: <sip:{}@{}>\r\n", self.id, self.at);
        let more = contact + &with_body(OFFER);
        self.signed(world, "INVITE", &uri, &format!("<{uri}>"), &more)
    }
}

/// The caller's side of a call that has come in.
struct Caller {
    phone: Phone,
    invite: String,
    leg: LegId,
}

impl Caller {
    fn calls(world: &mut World, number: &str) -> Self {
        Self::calls_with(Phone::anna(), world, number)
    }

    /// The same with another phone, but at the same address.
    fn calls_with(mut phone: Phone, world: &mut World, number: &str) -> Self {
        let invite = phone.invite(world, number);
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Called { leg, .. } = world.event() else {
            panic!("no call");
        };
        Self { phone, invite, leg }
    }

    /// Calls, is answered, and says that it knows.
    fn talks(world: &mut World) -> (Self, Got) {
        Self::talks_to(world, "102")
    }

    fn talks_to(world: &mut World, number: &str) -> (Self, Got) {
        let caller = Self::calls(world, number);
        let leg = caller.leg;
        let sdp = sdp(ANSWER);
        world.order(SignalOrder::Answer {
            leg,
            shown: None,
            sdp,
        });
        let ok = world.got_one(ANNA_AT, "200");
        world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
        assert_eq!(world.event(), SignalEvent::Confirmed { leg });
        world.nothing_went_out();
        (caller, ok)
    }

    /// `CANCEL`, or the `ACK` of a refusal: the same request with another method.
    fn about_invite(&self, method: &str, to: &str) -> String {
        let mut text = String::new();
        for line in self.invite.split("\r\n") {
            let line = match line.split_once(' ').unwrap_or_default() {
                ("INVITE", rest) => format!("{method} {rest}"),
                ("CSeq:", rest) => format!("CSeq: {}", rest.replace("INVITE", method)),
                ("To:", _) => format!("To: {to}"),
                ("Via:" | "From:" | "Call-ID:", _) => line.to_owned(),
                _ => continue,
            };
            text += &format!("{line}\r\n");
        }
        text + "\r\n"
    }

    fn cancel(&self) -> String {
        self.about_invite("CANCEL", "<sip:102@192.168.1.2>")
    }

    /// A request in the call that `ok` has begun. An `ACK` has the number of its `INVITE`.
    fn within(&self, method: &str, ok: &Got, more: &str) -> String {
        let (number, _) = ok.header("CSeq").split_once(' ').unwrap();
        let number: u32 = number.parse().unwrap();
        let number = number + u32::from(method != "ACK");
        let (from, to, call) = (ok.header("From"), ok.header("To"), ok.header("Call-ID"));
        let more = match more.contains("\r\n\r\n") {
            true => more.to_owned(),
            false => format!("{more}\r\n"),
        };
        format!(
            "{method} sip:rusterisk@{OFFICE} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {ANNA_AT};rport;branch=z9hG4bK{method}{number}\r\n\
             From: {from}\r\nTo: {to}\r\nCall-ID: {call}\r\nCSeq: {number} {method}\r\n{more}"
        )
    }
}

/// When a message is sent again, if it is one that has at most 4 seconds between two times.
const OFTEN: [f64; 10] = [0.5, 1.5, 3.5, 7.5, 11.5, 15.5, 19.5, 23.5, 27.5, 31.5];
/// The same for a call to a phone.
const SELDOM: [f64; 6] = [0.5, 1.5, 3.5, 7.5, 15.5, 31.5];
/// When a call goes out again to somebody who has said only 100, counted from that reply.
const TRYING: [f64; 4] = [1.0, 3.0, 7.0, 11.0];

fn each(times: &[f64], what: &str) -> Vec<(f64, String)> {
    times.iter().map(|time| (*time, what.to_owned())).collect()
}

fn gone(leg: LegId, why: Gone) -> SignalEvent {
    SignalEvent::Gone { leg, why }
}

fn answer(world: &mut World, leg: LegId) {
    answer_with(world, leg, None);
}

fn answer_with(world: &mut World, leg: LegId, shown: Option<Shown>) {
    let sdp = sdp(ANSWER);
    world.order(SignalOrder::Answer { leg, shown, sdp });
}

/// How much memory the only leg takes up.
#[track_caller]
fn size(world: &World) -> usize {
    let sizes: Vec<usize> = world.sip.legs.iter().map(|leg| leg.bytes()).collect();
    let [size] = sizes[..] else {
        panic!("{sizes:?}");
    };
    size
}

/// Ten values for `Record-Route`, as long as they can be.
fn long_routes() -> String {
    let route = format!("<sip:{}>", "r".repeat(690));
    format!("Record-Route: {}\r\n", [&*route; 10].join(","))
}

fn leg(n: u64) -> LegId {
    LegId {
        maker: Maker::Exchange,
        lane: Lane::Ordinary,
        n,
    }
}

/// Signs Ben's phone in and calls it.
fn ring_ben(world: &mut World, n: u64) -> (LegId, Got) {
    let contact = Phone::ben().register(world);
    call(world, leg(n), contact);
    (leg(n), world.got_one(BEN_AT, "INVITE"))
}

fn bens_phone(contact: ContactId) -> Destination {
    let device = DeviceId::parse(BEN).unwrap();
    Destination::Contact { device, contact }
}

fn record() -> RecordId {
    RecordId::generate(&mut Repeatable::new(5))
}

fn call(world: &mut World, leg: LegId, contact: ContactId) {
    call_that_may_be_help(world, leg, contact, false);
}

fn call_that_may_be_help(world: &mut World, leg: LegId, contact: ContactId, may_be_help: bool) {
    world.order(SignalOrder::Call {
        leg,
        record: record(),
        to: bens_phone(contact),
        shown: Shown {
            number: Some("101".into()),
            name: Some("Anna \"A\" O'Brien".into()),
        },
        call: None,
        may_be_help,
        sdp: sdp(OFFER),
    });
}

/// Ben's phone answers.
fn talk_to_ben(world: &mut World, n: u64) -> (LegId, Got) {
    let (leg, invite) = ring_ben(world, n);
    world.send(BEN_AT, &invite.reply("200 OK", "ben", ANSWER));
    let ack = world.got_one(BEN_AT, "ACK");
    let sdp = Some(sdp(ANSWER));
    assert_eq!(world.event(), SignalEvent::Answered { leg, sdp });
    (leg, ack)
}

/// The lines of the log that the owner sees.
type Lines = Arc<Mutex<Vec<String>>>;

/// `None`: nobody reads it.
struct Log(Option<Lines>);

struct Line(String);

impl Line {
    /// The whole name, of any phone that there can be.
    fn has_the_name_of_a_phone(&self) -> bool {
        let is_name = |part| std::str::from_utf8(part).is_ok_and(|it| DeviceId::parse(it).is_ok());
        self.0.as_bytes().windows(BEN.len()).any(is_name)
    }
}

impl tracing::field::Visit for Line {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn Debug) {
        self.0 += &format!("{field}={value:?} ");
    }
}

impl tracing::Subscriber for Log {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = Line(format!("{} ", event.metadata().level()));
        event.record(&mut line);
        assert!(!line.has_the_name_of_a_phone(), "{}", line.0);
        let is_shown = *event.metadata().level() <= tracing::Level::INFO;
        if let Some(lines) = self.0.as_ref().filter(|_| is_shown) {
            lines.lock().unwrap().push(line.0);
        }
    }

    // Nobody here uses spans.

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// Looks at every line of every test, whoever reads it.
fn watch_the_log() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing::subscriber::set_global_default(Log(None)).unwrap();
    });
}

/// Runs this with a log that keeps its lines.
fn with_log<T>(lines: &Lines, run: impl FnOnce() -> T) -> T {
    // While there is only one log, `tracing` asks the thread that comes to a line first whether
    // anybody reads it. In a test without a log that is a no, and it counts for good and for all.
    watch_the_log();
    tracing::subscriber::with_default(Log(Some(Arc::clone(lines))), run)
}
