//! Apps and pages come in through connections, which open and close at any time and carry any bytes.
//!
//! The front has looked at a key or a ticket before it says that a connection is open. So this is
//! about what somebody can do who has one: nothing in the name of another device, and nothing once
//! the connection is closed. As in `whole`, the input says step by step what happens, and most
//! messages begin as good ones and are then spoilt.

#![no_main]

use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
    net::IpAddr,
    sync::Arc,
    time::Duration,
};

use libfuzzer_sys::{
    arbitrary::{self, Unstructured},
    fuzz_target,
};
use link::{Device, Extension, Site};
use md5::{Digest, Md5};
use sip::{NewCalls, Out, Path, Settings, Sip};
use types::{
    Caller, Cause, ContactId, DatabaseId, Destination, DeviceId, DeviceKind, DigestSum,
    DisplayName, ExtensionId, ExtensionNumber, Lane, LegId, Maker, Net, Now, OfferId, REALM,
    RecordId, Registration, Rejection, Repeatable, Sdp, Shown, Side, SignalEvent, SignalOrder,
    SipDigest, Timestamp, Where, limits::CONNECTION_LOOKED_AT_AGAIN,
};

/// Anna's desk phone, in the office.
const ANNA: &str = "d00000000000000a1";
const ANNA_AT: &str = "192.168.1.11:5060";
/// Ben has a page and an app, and Anna has a page beside her phone.
const PAGE: &str = "d00000000000000c3";
const APP: &str = "d00000000000000e5";
const ANNAS_PAGE: &str = "d00000000000000f6";
/// In no site.
const NOBODY: &str = "d0000000000000099";
const DEVICES: [&str; 5] = [PAGE, APP, ANNAS_PAGE, ANNA, NOBODY];
/// Where the front can have seen somebody. The first looks like the office, and the second is the
/// address of Anna's phone as some networks write it.
const SEEN_AT: [&str; 4] = [
    "192.168.1.12",
    "::ffff:192.168.1.11",
    "203.0.113.77",
    "2001:db8::7",
];
/// Our address in the office, which nobody on a connection has to know.
const OFFICE: &str = "192.168.1.2";
/// How somebody on a connection names us and itself.
const OUR_NAME: &str = "rusterisk.invalid";
const ITS_NAME: &str = "x7.invalid";
/// Of the password that Anna's phone and the app have.
const DIGEST: &str = "00112233445566778899aabbccddeeff";
const ANOTHER_DIGEST: &str = "ffeeddccbbaa99887766554433221100";
const SDP: &str = "v=0\r\n";
/// Longer than a page may stay without coming in anew.
const LONG: Duration = Duration::from_secs(13 * 60 * 60);
/// How often the clock of one input may strike before its end. While a connection that only goes
/// on has a call, signalling looks once a second, and one of the waits is 50,000 seconds long.
/// One such wait has room, and many of them in one input took more time than a run gives one.
/// With none left the input is over: its wait stops where it is and no step follows.
const TURNS: u32 = 60_000;

fuzz_target!(|bytes: &[u8]| {
    let mut world = World::new();
    let mut input = Unstructured::new(bytes);
    // An error says that the input has ended in the middle of a step.
    while !input.is_empty() && world.turns_left > 0 && world.step(&mut input).is_ok() {}
    world.finish();
});

fn at(address: &str) -> Path {
    let remote = address.parse().unwrap();
    Path::Udp { socket: 0, remote }
}

fn local() -> Net {
    "192.168.0.0/16".parse().unwrap()
}

fn is_in_office(path: Path) -> bool {
    matches!(path, Path::Udp { socket: 0, remote } if local().contains(remote.ip()))
}

fn ip(path: Path) -> Option<IpAddr> {
    match path {
        Path::Udp { remote, .. } => Some(remote.ip()),
        Path::App { .. } => None,
    }
}

/// Whether this text has our address in the office, and not only a longer one that begins like it.
fn names_the_office(text: &str) -> bool {
    let mut after = text.split(OFFICE).skip(1);
    after.any(|rest| !rest.starts_with(|next: char| next.is_ascii_digit()))
}

/// The devices whose names stand in a message: who asked, who is asked, or about whom it is.
fn devices_in(text: &str) -> impl Iterator<Item = &'static str> {
    DEVICES
        .into_iter()
        .filter(move |device| text.contains(device))
}

/// How a message names its call, however it writes that header.
fn call_of(text: &str) -> String {
    let mut lines = text.split("\r\n").filter_map(|line| line.split_once(':'));
    let call = lines.find(|(name, _)| {
        let name = name.trim();
        name.eq_ignore_ascii_case("call-id") || name == "i"
    });
    call.map_or("", |(_, call)| call.trim()).to_owned()
}

/// The reply of a phone, if this only asks whether it is there.
fn yes(packet: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(packet);
    let (start, rest) = text.split_once("\r\n")?;
    let mut lines = rest.split("\r\n");
    let is_in_call = lines.any(|line| line.starts_with("To: ") && line.contains(";tag="));
    let is_question = start.starts_with("OPTIONS ") && !is_in_call;
    is_question.then(|| format!("SIP/2.0 200 OK\r\n{rest}"))
}

fn some_bytes<'a>(input: &mut Unstructured<'a>, most: usize) -> arbitrary::Result<&'a [u8]> {
    let length = input.int_in_range(0..=most)?;
    let left = input.len();
    input.bytes(length.min(left))
}

/// Puts other bytes in the place of a few.
fn spoil(message: &mut Vec<u8>, input: &mut Unstructured<'_>) -> arbitrary::Result<()> {
    for _ in 0..input.int_in_range(1..=3u8)? {
        let start = input.int_in_range(0..=message.len())?;
        let end = start + input.int_in_range(0..=8usize)?;
        let end = end.min(message.len());
        let bytes = some_bytes(input, 40)?;
        drop(message.splice(start..end, bytes.iter().copied()));
    }
    Ok(())
}

fn device(id: &str, kind: DeviceKind, digest: Option<&str>) -> Device {
    Device {
        id: DeviceId::parse(id).unwrap(),
        kind,
        digest: digest.map(|digest| SipDigest::parse(digest).unwrap()),
        connection_key: None,
        can_wake: false,
        office: None,
    }
}

/// `apps_digest`: of the password that the app has now.
fn site(apps_digest: &str, has_page: bool, has_app: bool) -> Arc<Site> {
    let mut ids = Repeatable::new(2);
    let mut extension = |number: &str, devices: Vec<Device>| {
        let number = ExtensionNumber::parse(number).unwrap();
        Extension {
            id: ExtensionId::generate(&mut ids),
            name: DisplayName::from(&number),
            number,
            devices,
            takes_messages: false,
            shows: None,
            minutes_a_day: None,
            seconds: 30,
            then: None,
            away: false,
        }
    };
    let annas = vec![
        device(ANNA, DeviceKind::Desk, Some(DIGEST)),
        device(ANNAS_PAGE, DeviceKind::Browser, None),
    ];
    let mut bens = Vec::new();
    if has_page {
        bens.push(device(PAGE, DeviceKind::Browser, None));
    }
    if has_app {
        bens.push(device(APP, DeviceKind::App, Some(apps_digest)));
    }
    Arc::new(Site {
        revision: 1,
        extensions: vec![extension("101", annas), extension("102", bens)],
        ..Site::empty(DatabaseId::generate(&mut Repeatable::new(1)))
    })
}

fn new_sip(site: Arc<Site>) -> Sip {
    let settings = Settings {
        office: format!("{OFFICE}:5060").parse().unwrap(),
        public: Some([198, 51, 100, 7].into()),
        local: vec![local()],
        emergency_without_sign_in: true,
        signs_in: true,
    };
    Sip::new(settings, site, Box::new(Repeatable::new(7)))
}

/// A connection that the front has opened and that nobody has closed.
#[derive(Clone, Copy)]
struct Open {
    /// Whose key or ticket the front has seen on it.
    device: &'static str,
    address: IpAddr,
}

/// Somebody who says something, and how they write it.
struct Speaker {
    path: Path,
    /// Who they say they are.
    id: &'static str,
    /// How they name us.
    us: &'static str,
    via: &'static str,
    contact: String,
}

struct World {
    sip: Sip,
    site: Arc<Site>,
    now: Duration,
    /// All that the exchange has heard of, the newest last.
    legs: Vec<LegId>,
    /// Those of the packet that went out last. A newer one takes the place of an older one.
    headers: BTreeMap<String, String>,
    open: BTreeMap<u64, Open>,
    /// The open ones of devices that are in the site no more, and since when each has no leg.
    left: BTreeMap<u64, Option<Duration>>,
    /// Whose each connection was, also once it has ended.
    was: BTreeMap<u64, &'static str>,
    /// The calls that each device has heard of or spoken of on a connection that was open. A call
    /// goes with its device from one connection to the next.
    calls: BTreeMap<&'static str, BTreeSet<String>>,
    /// The front counts its connections up, and never uses a number twice.
    next: u64,
    /// Where each device has signed in last.
    contacts: BTreeMap<DeviceId, ContactId>,
    /// Where the request comes from that is looked at now.
    from: Option<IpAddr>,
    /// Where the last packet went, and whether it was a reply.
    path: Path,
    is_reply: bool,
    /// Whether Anna's phone replies when it is asked whether it is there.
    phone_says_yes: bool,
    /// The connections on which somebody has written our address in the office. To those it can
    /// come back in what we reply, and to no other. Not by the call: what names a call is not
    /// always repeated byte for byte.
    office_was_named: BTreeSet<u64>,
    /// The calls of which we have said something in the office that has our address there, each
    /// with the devices that the message named. An app can call for help in the office without
    /// its connection, and what that call has said to it there is repeated to it as it was said,
    /// also on a connection. What only another device heard in the office is for no connection.
    said_in_office: BTreeSet<(&'static str, String)>,
    /// The number of the step, so that nothing comes twice by accident.
    n: u32,
    /// How often the clock may still strike, see `TURNS`.
    turns_left: u32,
}

impl World {
    fn new() -> Self {
        let site = site(DIGEST, true, true);
        let mut world = Self {
            sip: new_sip(site.clone()),
            site,
            now: Duration::from_secs(1000),
            legs: Vec::new(),
            headers: BTreeMap::new(),
            open: BTreeMap::new(),
            left: BTreeMap::new(),
            was: BTreeMap::new(),
            calls: BTreeMap::new(),
            next: 1,
            contacts: BTreeMap::new(),
            from: None,
            path: at(ANNA_AT),
            is_reply: false,
            phone_says_yes: true,
            office_was_named: BTreeSet::new(),
            said_in_office: BTreeSet::new(),
            n: 0,
            turns_left: TURNS,
        };
        world.begin();
        world.restore(vec![Registration {
            device: DeviceId::parse(ANNA).unwrap(),
            contact: format!("sip:anna@{ANNA_AT}").into(),
            address: ANNA_AT.parse().unwrap(),
            seconds_left: 300,
            signed_with: Some(DigestSum::of(&SipDigest::parse(DIGEST).unwrap())),
        }]);
        world
    }

    /// Something is due from the start on.
    fn begin(&mut self) {
        self.act(|sip, now, out| sip.due(now, out));
    }

    fn act(&mut self, act: impl FnOnce(&mut Sip, Now, &mut Out)) -> Out {
        let (now, mut out) = (self.moment(), Out::default());
        let from = self.from.take();
        act(&mut self.sip, now, &mut out);
        let next = self.sip.next_due();
        assert!(next.is_none_or(|next| next > self.now), "it would spin");
        let mut replies = Vec::new();
        for (path, packet) in &out.packets {
            let text = String::from_utf8_lossy(packet);
            if let Path::App { connection } = path {
                let call = call_of(&text);
                let Some(open) = self.open.get(connection) else {
                    // A call whose connection has ended says what it has left to say, and nobody
                    // hears it. That can be the last connection of its device, on which nothing was
                    // said of it. Nothing new goes where nobody is: no call rings there.
                    let device = self.was.get(connection);
                    let calls = device.and_then(|device| self.calls.get(device));
                    assert!(
                        calls.is_some_and(|calls| calls.contains(&call)),
                        "a packet for {path:?}, which is not open, and for no call of its device"
                    );
                    continue;
                };
                let is_known = self.office_was_named.contains(connection)
                    || self.said_in_office.contains(&(open.device, call.clone()));
                let is_told = names_the_office(&text) && !is_known;
                assert!(!is_told, "{path:?} hears where the office is: {text}");
                self.calls.entry(open.device).or_default().insert(call);
                self.remember(*path, packet);
                continue;
            }
            // Anna's phone has signed in. Anybody else in the office gets only a reply.
            let to = ip(*path);
            let is_annas = to == ip(at(ANNA_AT));
            assert!(is_in_office(*path), "a packet for {path:?}");
            assert!(
                is_annas || to == from,
                "nobody at {path:?} has said anything"
            );
            if names_the_office(&text) {
                let call = call_of(&text);
                let heard = devices_in(&text).map(|device| (device, call.clone()));
                self.said_in_office.extend(heard);
            }
            if let Some(reply) = yes(packet).filter(|_| self.phone_says_yes) {
                replies.push((*path, reply));
                continue;
            }
            self.remember(*path, packet);
        }
        // Only now: they are closed once the packets are on their way.
        for (connection, _) in &out.close {
            let was_open = self.open.remove(connection).is_some();
            assert!(
                was_open,
                "connection {connection} is closed, and was not open"
            );
        }
        for event in &out.events {
            match event {
                SignalEvent::Called { leg, .. } => {
                    assert!(!self.legs.contains(leg), "{leg:?} came twice");
                    self.legs.push(*leg);
                }
                SignalEvent::Registered {
                    device, contact, ..
                } => {
                    self.contacts.insert(device.clone(), *contact);
                }
                _ => {}
            }
        }
        self.leave();
        self.look();
        for (path, reply) in replies {
            self.receive(path, reply.as_bytes());
        }
        out
    }

    /// Whoever is in the site no more has no way in any more either. A connection of such a
    /// device stays for the legs that it has there, so that a call for help does not lose its
    /// phone, and until signalling has looked at it once more.
    fn leave(&mut self) {
        for (connection, without_leg) in mem::take(&mut self.left) {
            let Some(it) = self.open.get(&connection) else {
                continue;
            };
            let since = match self.sip.has_leg_at(Path::App { connection }) {
                true => None,
                false => Some(without_leg.unwrap_or(self.now)),
            };
            let long = since.map(|since| self.now.saturating_sub(since));
            assert!(
                long.is_none_or(|long| long <= CONNECTION_LOOKED_AT_AGAIN),
                "{connection} stays open for {}",
                it.device
            );
            self.left.insert(connection, since);
        }
    }

    /// Whoever is signed in through a connection has one that is open. A call to anybody else would
    /// go nowhere.
    fn look(&self) {
        for phone in self.sip.phones(self.moment()) {
            let Where::Front(address) = phone.address else {
                continue;
            };
            let is_theirs = |it: &Open| it.device == phone.device.as_str() && it.address == address;
            assert!(
                self.open.values().any(is_theirs),
                "{} is signed in without a connection",
                phone.device.as_str()
            );
        }
    }

    fn moment(&self) -> Now {
        Now {
            since_start: self.now,
            wall: Timestamp::UNIX_EPOCH,
        }
    }

    fn remember(&mut self, path: Path, packet: &[u8]) {
        let text = String::from_utf8_lossy(packet);
        let mut lines = text.split("\r\n");
        self.path = path;
        self.is_reply = lines
            .next()
            .is_some_and(|line| line.starts_with("SIP/2.0 "));
        for (name, value) in lines.map_while(|line| line.split_once(": ")) {
            self.headers.insert(name.to_owned(), value.to_owned());
        }
    }

    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |value| value.as_str())
    }

    fn kind(&self, id: &str) -> Option<DeviceKind> {
        let mut devices = self.site.extensions.iter().flat_map(|it| &it.devices);
        devices.find(|it| it.id.as_str() == id).map(|it| it.kind)
    }

    fn step(&mut self, input: &mut Unstructured<'_>) -> arbitrary::Result<()> {
        self.n += 1;
        match input.int_in_range(0..=11u8)? {
            0 => {
                let path = self.place(input)?;
                let bytes = some_bytes(input, 2000)?;
                self.receive(path, bytes);
            }
            1 => {
                let millis = *input.choose(&[10, 500, 4_000, 40_000, 400_000, 50_000_000])?;
                self.wait(Duration::from_millis(millis));
            }
            2 => self.look_after(input)?,
            3 | 4 => self.opens(input)?,
            5 => self.closes(input)?,
            6 | 7 => self.order(input)?,
            _ => {
                let (mut path, message) = self.message(input)?;
                let mut message = message.into_bytes();
                if input.ratio(1u8, 8u8)? {
                    path = self.place(input)?;
                }
                if input.ratio(1u8, 2u8)? {
                    spoil(&mut message, input)?;
                }
                self.receive(path, &message);
            }
        }
        Ok(())
    }

    /// Anywhere at all: the phone in the office, somebody outside, and any connection, whether it
    /// is open, was open or has never been.
    fn place(&self, input: &mut Unstructured<'_>) -> arbitrary::Result<Path> {
        Ok(match input.int_in_range(0..=5u8)? {
            0 => at(ANNA_AT),
            1 => at("203.0.113.5:5060"),
            _ => Path::App {
                connection: input.int_in_range(0..=self.next)?,
            },
        })
    }

    // What the front says.

    fn opens(&mut self, input: &mut Unstructured<'_>) -> arbitrary::Result<()> {
        let device = *input.choose(&DEVICES)?;
        let address: IpAddr = input.choose(&SEEN_AT)?.parse().unwrap();
        let connection = self.next;
        self.next += 1;
        let (id, mut is_taken) = (DeviceId::parse(device).unwrap(), false);
        self.act(|sip, now, out| is_taken = sip.opened(now, connection, &id, address, out));
        // Only apps and pages of the site have connections. The front closes any other by itself.
        let kinds = [Some(DeviceKind::App), Some(DeviceKind::Browser)];
        let is_expected = kinds.contains(&self.kind(device));
        assert_eq!(is_taken, is_expected, "{device} on a connection");
        if is_taken {
            let address = address.to_canonical();
            self.open.insert(connection, Open { device, address });
            self.was.insert(connection, device);
        }
        Ok(())
    }

    /// The connection has ended by itself, or its page has said goodbye. The network can say that
    /// of one that is closed already.
    fn closes(&mut self, input: &mut Unstructured<'_>) -> arbitrary::Result<()> {
        let open: Vec<u64> = self.open.keys().copied().collect();
        let connection = match !open.is_empty() && input.ratio(3u8, 4u8)? {
            true => *input.choose(&open)?,
            false => input.int_in_range(0..=self.next)?,
        };
        let has_left = input.ratio(1u8, 2u8)?;
        // From here on nothing can go there.
        self.open.remove(&connection);
        self.act(|sip, now, out| sip.closed(now, connection, has_left, out));
        Ok(())
    }

    fn receive(&mut self, path: Path, bytes: &[u8]) {
        self.from = ip(path);
        let open = match path {
            Path::App { connection } => self.open.get(&connection).copied(),
            Path::Udp { .. } => None,
        };
        if let Some(open) = open {
            let text = String::from_utf8_lossy(bytes);
            if let Path::App { connection } = path
                && names_the_office(&text)
            {
                self.office_was_named.insert(connection);
            }
            self.calls
                .entry(open.device)
                .or_default()
                .insert(call_of(&text));
        }
        let out = self.act(|sip, now, out| sip.received(now, path, bytes, out));
        // Her phone says in its sign-in where it listens, and that can be another port than the one
        // that it speaks from. What comes from there is hers as well, as for what goes out.
        let is_annas = ip(path) == ip(at(ANNA_AT));
        if open.is_none() && !is_annas {
            assert!(out == Out::default(), "{path:?} was heard");
            return;
        }
        // On a connection, the device that the front has seen there and no other. In the office,
        // the phone. The app has a password too, and there it is good for a call for help only.
        let may_be = |device: &str, for_help: bool| match open {
            Some(open) => device == open.device,
            None => device == ANNA || (device == APP && for_help),
        };
        for event in &out.events {
            let mut for_help = false;
            let device = match event {
                SignalEvent::Called { leg, from, .. } => match from {
                    Caller::Device(device) => {
                        for_help = leg.lane == Lane::Emergency;
                        device
                    }
                    // Whoever has a connection has shown who it is.
                    Caller::Stranger(_) if open.is_none() => continue,
                    _ => panic!("{from:?} has called from {path:?}"),
                },
                SignalEvent::Registered {
                    device, address, ..
                } => {
                    let seen = open.map_or(ip(path), |it| Some(it.address));
                    assert_eq!(Some(*address), seen, "{device:?} is somewhere else");
                    device
                }
                SignalEvent::Unregistered { device } => device,
                _ => continue,
            };
            assert!(
                may_be(device.as_str(), for_help),
                "{device:?} from {path:?}"
            );
        }
    }

    /// Goes from one timer to the next, as the engine does.
    fn wait(&mut self, time: Duration) {
        let end = self.now + time;
        while let Some(next) = self.sip.next_due().filter(|next| *next <= end) {
            // A wait that is cut short is a shorter wait, and nothing is skipped.
            let Some(left) = self.turns_left.checked_sub(1) else {
                return;
            };
            self.turns_left = left;
            self.now = next;
            self.act(|sip, now, out| sip.due(now, out));
        }
        self.now = end;
    }

    // What apps, pages and the phone say.

    /// Somebody who begins something: mostly on a connection that is open, as the device of that
    /// connection.
    fn somebody(&self, input: &mut Unstructured<'_>) -> arbitrary::Result<Speaker> {
        let open: Vec<(&u64, &Open)> = self.open.iter().collect();
        if open.is_empty() || input.ratio(1u8, 4u8)? {
            return Ok(Speaker {
                path: at(ANNA_AT),
                id: ANNA,
                us: OFFICE,
                via: "SIP/2.0/UDP 192.168.1.11:5060;rport",
                contact: format!("<sip:{ANNA}@{ANNA_AT}>"),
            });
        }
        let (connection, its) = *input.choose(&open)?;
        let id = match input.ratio(1u8, 8u8)? {
            true => *input.choose(&DEVICES)?,
            false => its.device,
        };
        Ok(Speaker {
            path: Path::App {
                connection: *connection,
            },
            id,
            us: OUR_NAME,
            via: "SIP/2.0/WSS x7.invalid;rport",
            contact: format!("<sip:x@{ITS_NAME};transport=ws>"),
        })
    }

    /// A good message, and where it comes from.
    fn message(&self, input: &mut Unstructured<'_>) -> arbitrary::Result<(Path, String)> {
        let (path, head) = match input.int_in_range(0..=3u8)? {
            0 | 1 => {
                let speaker = self.somebody(input)?;
                let (method, user) = *input.choose(&[
                    ("REGISTER", ""),
                    ("REGISTER", ""),
                    ("INVITE", "101@"),
                    ("INVITE", "102@"),
                    ("INVITE", "000@"),
                    ("OPTIONS", ""),
                ])?;
                let more = *input.choose(&["", "", "Expires: 0\r\n", "Expires: 60\r\n"])?;
                // A device that comes back with the same name for its registrations is the same
                // one, and its calls go with it.
                let again = *input.choose(&["", "", "", "-again"])?;
                let head = self.begins(&speaker, method, user, again) + more;
                (speaker.path, head)
            }
            2 => {
                let methods = ["INVITE", "ACK", "BYE", "CANCEL", "INFO", "REFER", "NOTIFY"];
                let method = *input.choose(&methods)?;
                let path = self.other_end(input)?;
                let mut head = self.goes_on(method, path);
                if method == "REFER" {
                    let us = self.name_for(path);
                    head += &self.signature(APP, method, &format!("sip:{us}"));
                    head += &self.goes_to(input.choose(&["101", "000", "anna"])?, us, input)?;
                }
                (path, head)
            }
            _ => {
                let status = *input.choose(&[
                    "100 Trying",
                    "180 Ringing",
                    "200 OK",
                    "302 Moved Temporarily",
                    "481 Call Does Not Exist",
                    "486 Busy Here",
                    "491 Request Pending",
                    "401 Unauthorized",
                    "503 Service Unavailable",
                ])?;
                let path = self.other_end(input)?;
                (path, self.replies(status, path))
            }
        };
        let body = match input.int_in_range(0..=2u8)? {
            0 | 1 => format!("Content-Type: application/sdp\r\n\r\n{SDP}"),
            _ => "Content-Length: 0\r\n\r\n".to_owned(),
        };
        Ok((path, head + &body))
    }

    /// How whoever is at this end names us.
    fn name_for(&self, path: Path) -> &'static str {
        match path {
            Path::Udp { .. } => OFFICE,
            Path::App { .. } => OUR_NAME,
        }
    }

    /// Whoever got the last packet. A page or an app can be on another connection by now, and
    /// somebody else can say that the call is theirs.
    fn other_end(&self, input: &mut Unstructured<'_>) -> arbitrary::Result<Path> {
        let open: Vec<u64> = self.open.keys().copied().collect();
        match !open.is_empty() && input.ratio(1u8, 4u8)? {
            true => Ok(Path::App {
                connection: *input.choose(&open)?,
            }),
            false => Ok(self.path),
        }
    }

    /// To whom somebody gives their call, or with which other one they join it.
    fn goes_to(
        &self,
        number: &str,
        us: &str,
        input: &mut Unstructured<'_>,
    ) -> arbitrary::Result<String> {
        let sub = *input.choose(&["", "", "Refer-Sub: false\r\n"])?;
        if input.ratio(1u8, 2u8)? {
            return Ok(format!("Refer-To: <sip:{number}@{us}>\r\n{sub}"));
        }
        let tag = |name| {
            let (_, tag) = self.header(name).split_once(";tag=").unwrap_or_default();
            tag
        };
        let (call, from, to) = (self.header("Call-ID"), tag("From"), tag("To"));
        Ok(format!(
            "Refer-To: <sip:{number}@{us}?Replaces={call};to-tag={to};from-tag={from}>\r\n{sub}"
        ))
    }

    fn begins(&self, speaker: &Speaker, method: &str, user: &str, again: &str) -> String {
        let (Speaker { id, us, via, .. }, n) = (speaker, self.n);
        let uri = format!("sip:{user}{us}");
        let signature = self.signature(id, method, &uri);
        let (to, call) = match method {
            "INVITE" => (format!("<{uri}>"), format!("{n}@{ITS_NAME}")),
            _ => (
                format!("<sip:{id}@{us}>"),
                format!("registrations-of-{id}{again}"),
            ),
        };
        format!(
            "{method} {uri} SIP/2.0\r\n\
             Via: {via};branch=z9hG4bK{n}\r\n\
             Max-Forwards: 70\r\n\
             From: \"Somebody\" <sip:{id}@{us}>;tag=far{n}\r\n\
             To: {to}\r\n\
             Call-ID: {call}\r\n\
             CSeq: {n} {method}\r\n\
             User-Agent: Example T{n}\r\n\
             Contact: {}\r\n\
             {signature}",
            speaker.contact
        )
    }

    /// Nothing as long as nobody has got a challenge.
    fn signature(&self, id: &str, method: &str, uri: &str) -> String {
        let challenge = self.header("WWW-Authenticate").split_once("nonce=\"");
        let nonce = challenge.and_then(|(_, rest)| rest.split_once('"'));
        let Some((nonce, _)) = nonce else {
            return String::new();
        };
        let md5 = |text: String| -> String {
            let digest = Md5::digest(text);
            digest.iter().map(|byte| format!("{byte:02x}")).collect()
        };
        let count = format!("{:08x}", self.n);
        let what = md5(format!("{method}:{uri}"));
        let response = md5(format!("{DIGEST}:{nonce}:{count}:c:auth:{what}"));
        format!(
            "Authorization: Digest username=\"{id}\", realm=\"{REALM}\", nonce=\"{nonce}\", \
             uri=\"{uri}\", response=\"{response}\", algorithm=MD5, cnonce=\"c\", qop=auth, \
             nc={count}\r\n"
        )
    }

    /// A request in the call that the last packet belongs to, from whoever is at this end.
    fn goes_on(&self, method: &str, path: Path) -> String {
        // In a request of ours, the other end is the one that it was sent to.
        let (far, near) = match self.is_reply {
            true => ("From", "To"),
            false => ("To", "From"),
        };
        let (transport, its) = match path {
            Path::Udp { .. } => ("UDP", ANNA_AT),
            Path::App { .. } => ("WSS", ITS_NAME),
        };
        let (via, number) = match method {
            // These are about a request that was there before.
            "ACK" | "CANCEL" => {
                let number = self.header("CSeq").split(' ').next();
                let number = number.unwrap_or_default().to_owned();
                (self.header("Via").to_owned(), number)
            }
            _ => {
                let n = self.n;
                let via = format!("SIP/2.0/{transport} {its};branch=z9hG4bK{n}");
                (via, n.to_string())
            }
        };
        format!(
            "{method} sip:{} SIP/2.0\r\n\
             Via: {via}\r\n\
             From: {}\r\n\
             To: {}\r\n\
             Call-ID: {}\r\n\
             CSeq: {number} {method}\r\n\
             Contact: <sip:x@{its}>\r\n",
            self.name_for(path),
            self.header(far),
            self.header(near),
            self.header("Call-ID"),
        )
    }

    /// To the last request that went out. If `To` has a tag already, that is the one that counts.
    fn replies(&self, status: &str, path: Path) -> String {
        let its = match path {
            Path::Udp { .. } => ANNA_AT,
            Path::App { .. } => ITS_NAME,
        };
        format!(
            "SIP/2.0 {status}\r\n\
             Via: {}\r\n\
             From: {}\r\n\
             To: {};tag=far\r\n\
             Call-ID: {}\r\n\
             CSeq: {}\r\n\
             Contact: <sip:x@{its}>\r\n",
            self.header("Via"),
            self.header("From"),
            self.header("To"),
            self.header("Call-ID"),
            self.header("CSeq"),
        )
    }

    // What the rest of the engine wants.

    fn order(&mut self, input: &mut Unstructured<'_>) -> arbitrary::Result<()> {
        let sdp = Sdp::new(SDP).unwrap();
        let what = input.int_in_range(0..=10u8)?;
        let newest = self.legs.last().copied();
        let Some(newest) = newest.filter(|_| what > 0) else {
            let lane = *input.choose(&[Lane::Ordinary, Lane::Ordinary, Lane::Emergency])?;
            let device = *input.choose(&DEVICES)?;
            self.call(lane, device, sdp);
            return Ok(());
        };
        let leg = match input.ratio(3u8, 4u8)? {
            true => newest,
            false => *input.choose(&self.legs)?,
        };
        let id = OfferId {
            by: *input.choose(&[Side::Us, Side::Them])?,
            n: input.int_in_range(0..=3u32)?,
        };
        let order = match what {
            1 => SignalOrder::Progress { leg, early: None },
            2 => SignalOrder::Progress {
                leg,
                early: Some(sdp),
            },
            3 | 4 => SignalOrder::Answer {
                leg,
                shown: (what == 4).then(|| Shown {
                    number: Some("101".into()),
                    name: Some("Anna".into()),
                }),
                sdp,
            },
            5 => SignalOrder::Offer { leg, id, sdp },
            6 => SignalOrder::Accept { leg, id, sdp },
            7 => SignalOrder::Reject {
                leg,
                id,
                why: Rejection::NotAcceptable,
            },
            8 => SignalOrder::TransferResult {
                leg,
                result: input.ratio(1u8, 2u8)?.then_some(()).ok_or(Cause::NotFound),
            },
            9 => SignalOrder::Ask { leg },
            _ => SignalOrder::End {
                leg,
                why: *input.choose(&[Cause::HungUp, Cause::Busy, Cause::AnsweredElsewhere])?,
            },
        };
        self.act(|sip, now, out| sip.order(now, order, out));
        Ok(())
    }

    /// Rings a device where it has signed in last, whether it is still there or not.
    fn call(&mut self, lane: Lane, device: &str, sdp: Sdp) {
        let leg = LegId {
            maker: Maker::Exchange,
            lane,
            n: self.n.into(),
        };
        self.legs.push(leg);
        let device = DeviceId::parse(device).unwrap();
        let contact = self.contacts.get(&device).copied();
        let order = SignalOrder::Call {
            leg,
            record: RecordId::generate(&mut Repeatable::new(5)),
            to: Destination::Contact {
                device,
                contact: contact.unwrap_or(ContactId(1)),
            },
            shown: Shown {
                number: Some("101".into()),
                name: None,
            },
            call: None,
            may_be_help: lane == Lane::Emergency,
            sdp,
        };
        self.act(|sip, now, out| sip.order(now, order, out));
    }

    fn look_after(&mut self, input: &mut Unstructured<'_>) -> arbitrary::Result<()> {
        match input.int_in_range(0..=5u8)? {
            0 => self.sip.take(NewCalls::All),
            1 => {
                let few = [NewCalls::CallsBack, NewCalls::OnlyForHelp];
                self.sip.take(*input.choose(&few)?);
            }
            2 => self.phone_says_yes = !self.phone_says_yes,
            3 => {
                let digest = *input.choose(&[DIGEST, ANOTHER_DIGEST])?;
                let (has_page, has_app) = (input.ratio(3u8, 4u8)?, input.ratio(3u8, 4u8)?);
                self.site = site(digest, has_page, has_app);
                let site = self.site.clone();
                // Only these are looked at after each step, so that a step costs little.
                let is_gone = |it: &Open| self.kind(it.device).is_none();
                let gone = self.open.iter().filter(|(_, it)| is_gone(it));
                let left = gone.map(|(connection, _)| {
                    let without_leg = self.left.get(connection).copied().flatten();
                    (*connection, without_leg)
                });
                let left: BTreeMap<_, _> = left.collect();
                self.left = left;
                let for_help = |sip: &Sip| -> Vec<LegId> {
                    let open = sip.open().into_iter();
                    open.filter(|leg| leg.lane == Lane::Emergency).collect()
                };
                let before = for_help(&self.sip);
                self.act(|sip, now, out| sip.site(now, site, out));
                // No call for help ends because the site is another one. What becomes of the
                // connections of whoever is in it no more, `leave` holds.
                assert_eq!(for_help(&self.sip), before, "a call for help has ended");
            }
            4 => {
                // A restart. All calls and all connections are lost, and the desk phone is not.
                let kept = self.sip.registrations(self.moment());
                self.sip = new_sip(self.site.clone());
                self.legs.clear();
                self.open.clear();
                self.contacts.clear();
                self.begin();
                self.restore(kept.clone());
                assert_eq!(self.sip.registrations(self.moment()), kept);
                let phones = self.sip.phones(self.moment());
                assert_eq!(phones.len(), kept.len());
            }
            _ => {
                self.check(Lane::Ordinary);
                self.check(Lane::Emergency);
            }
        }
        Ok(())
    }

    fn restore(&mut self, kept: Vec<Registration>) {
        self.act(|sip, now, out| sip.restore(now, kept, out));
    }

    /// Tells `Sip` which legs there should be.
    fn check(&mut self, lane: Lane) {
        let legs = self.legs.iter().copied();
        let legs: Vec<LegId> = legs.filter(|leg| leg.lane == lane).collect();
        let order = SignalOrder::Check { lane, legs };
        self.act(|sip, now, out| sip.order(now, order, out));
    }

    /// Ends every call. Some time later no page is left, and once the apps have gone as well,
    /// nothing may be left of anything.
    fn finish(&mut self) {
        for leg in self.legs.clone() {
            let why = Cause::HungUp;
            let order = SignalOrder::End { leg, why };
            self.act(|sip, now, out| sip.order(now, order, out));
        }
        // A phone that replies would only stay longer, and take most of the time that a run has.
        self.phone_says_yes = false;
        // The end is not cut short: it has to see that nothing stays.
        self.turns_left = u32::MAX;
        self.wait(LONG);
        let is_page = |it: &Open| self.kind(it.device) == Some(DeviceKind::Browser);
        let pages = self.open.values().filter(|it| is_page(it)).count();
        assert_eq!(pages, 0, "a page has stayed without coming in anew");
        let apps: Vec<u64> = self.open.keys().copied().collect();
        for connection in apps {
            self.open.remove(&connection);
            self.act(|sip, now, out| sip.closed(now, connection, true, out));
        }
        self.wait(LONG);
        assert_eq!(self.sip.next_due(), None, "something stays for ever");
        let left = self.sip.legs(Lane::Ordinary) + self.sip.legs(Lane::Emergency);
        assert_eq!(left, 0, "a leg is still there");
        assert_eq!(self.sip.phones(self.moment()).len(), 0, "a phone is left");
    }
}
