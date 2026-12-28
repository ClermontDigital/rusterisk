//! A whole `Sip` gets any bytes from anywhere, and any orders at any time.
//!
//! The input says step by step what happens. Chance alone would never hit on the tags, branches and
//! signatures that hold a call together. So most messages begin as good ones and are then spoilt.

#![no_main]

use std::{
    collections::{BTreeMap, BTreeSet},
    net::IpAddr,
    sync::Arc,
    time::Duration,
};

use libfuzzer_sys::{
    arbitrary::{self, Unstructured},
    fuzz_target,
};
use link::{Device, Extension, NumberFormat, ShownIn, Site, Trunk, TrunkPassword, TrunkSignIn};
use md5::{Digest, Md5};
use sip::{NewCalls, Out, Path, Settings, Sip};
use types::{
    Caller, Cause, ContactId, DatabaseId, Destination, DeviceId, DeviceKind, Dialled, DigestSum,
    DisplayName, ExtensionId, ExtensionNumber, FullNumber, Lane, LegId, Maker, Net, Now, OfferId,
    OfficeId, REALM, RecordId, Registration, Rejection, Repeatable, Sdp, Secret, Shown, Side,
    SignalEvent, SignalOrder, SipDigest, Timestamp, ToSend, TrunkId, Where,
};

#[derive(Clone, Copy)]
struct Phone {
    id: &'static str,
    at: &'static str,
    /// What it can write into `Via` about itself. Without `rport`, replies go to the port in there,
    /// unless a router has changed the address.
    vias: [&'static str; 4],
}

const ANNA: Phone = Phone {
    id: "d00000000000000a1",
    at: "192.168.1.11:5060",
    vias: [
        "192.168.1.11:5060;rport",
        "192.168.1.11",
        "192.168.1.11:5062",
        "10.11.12.7:5062",
    ],
};
const BEN: Phone = Phone {
    id: "d00000000000000b2",
    at: "192.168.1.12:5060",
    vias: [
        "192.168.1.12:5060;rport",
        "192.168.1.12",
        "192.168.1.12:5062",
        "10.11.12.8:5062",
    ],
};
/// Where a phone can say that it is. Nobody is at the last one, so nothing may ever go there.
const CONTACTS: [&str; 3] = [BEN.at, ANNA.at, "192.168.1.99"];
/// Someone in the office who never signs in.
const STRANGER: &str = "192.168.1.13:5060";
/// What the site calls at the provider of its line, and another machine there.
const SERVER: &str = "203.0.113.10:5060";
const MACHINE: &str = "203.0.113.11:5080";
/// Of the password that both phones have.
const DIGEST: &str = "00112233445566778899aabbccddeeff";
const ANOTHER_DIGEST: &str = "ffeeddccbbaa99887766554433221100";
const SDP: &str = "v=0\r\n";
/// Has the sound among other things, as some phones send it in a call for help.
const PARTS: &str = "--x\r\nContent-Type: application/sdp\r\n\r\nv=0\r\n\r\n--x\r\n\
                     Content-Type: application/pidf+xml\r\n\r\n<a/>\r\n--x--\r\n";
/// Longer than any phone stays registered.
const LONG: Duration = Duration::from_secs(2 * 60 * 60);

fuzz_target!(|bytes: &[u8]| {
    let mut world = World::new();
    let mut input = Unstructured::new(bytes);
    // An error says that the input has ended in the middle of a step.
    while !input.is_empty() && world.step(&mut input).is_ok() {}
    world.finish();
});

fn at(address: &str) -> Path {
    let remote = address.parse().unwrap();
    Path::Udp { socket: 0, remote }
}

fn on_the_line(address: &str) -> Path {
    let remote = address.parse().unwrap();
    Path::Udp { socket: 1, remote }
}

/// The line that signs in. Nobody calls on it.
fn on_the_other_line(address: &str) -> Path {
    let remote = address.parse().unwrap();
    Path::Udp { socket: 2, remote }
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

/// Whether both are the same machine. A message can say on which port of it the reply is wanted.
fn is_same_machine(a: Path, b: Path) -> bool {
    match (a, b) {
        (Path::Udp { remote: a, .. }, Path::Udp { remote: b, .. }) => a.ip() == b.ip(),
        _ => a == b,
    }
}

fn ip(path: Path) -> Option<IpAddr> {
    match path {
        Path::Udp { remote, .. } => Some(remote.ip()),
        Path::App { .. } => None,
    }
}

fn local() -> Net {
    "192.168.0.0/16".parse().unwrap()
}

fn is_in_office(path: Path) -> bool {
    matches!(path, Path::Udp { socket: 0, remote } if local().contains(remote.ip()))
}

fn provider() -> Net {
    "203.0.113.0/24".parse().unwrap()
}

/// Whether the provider can be there, on the port of one of its lines.
fn is_provider(path: Path) -> bool {
    matches!(path, Path::Udp { socket: 1 | 2, remote } if provider().contains(remote.ip()))
}

/// Anywhere at all.
fn place(input: &mut Unstructured<'_>) -> arbitrary::Result<Path> {
    let remote = ANNA.at.parse().unwrap();
    let places = [
        at(ANNA.at),
        at(BEN.at),
        at("192.168.1.12:6000"),
        at(STRANGER),
        at("203.0.113.5:5060"),
        Path::Udp { socket: 1, remote },
        on_the_line(SERVER),
        on_the_line(MACHINE),
        on_the_other_line(SERVER),
        on_the_other_line(MACHINE),
        Path::App { connection: 1 },
    ];
    input.choose(&places).copied()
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

fn line() -> Trunk {
    let (server, _) = SERVER.split_once(':').unwrap();
    Trunk {
        id: TrunkId(1),
        name: DisplayName::parse("Line").unwrap(),
        office: OfficeId(1),
        server: server.into(),
        port: None,
        networks: vec![provider()],
        our_port: 5062,
        inside: false,
        sign_in: None,
        domain: None,
        from_user: None,
        shown_in: ShownIn::AssertedIdentity,
        main_number: FullNumber::parse("+61733334444").unwrap(),
        sends: NumberFormat::National,
        calls: 10,
        minutes_a_day: 600,
    }
}

fn line_that_signs_in() -> Trunk {
    Trunk {
        id: TrunkId(2),
        our_port: 5063,
        sign_in: Some(TrunkSignIn {
            user: "office".into(),
            password: TrunkPassword::This(Secret::parse("example").unwrap()),
            register: true,
        }),
        ..line()
    }
}

fn site(bens_digest: &str, has_lines: bool) -> Arc<Site> {
    let mut ids = Repeatable::new(2);
    let mut extension = |number: &str, id: &str, digest: &str| {
        let number = ExtensionNumber::parse(number).unwrap();
        Extension {
            id: ExtensionId::generate(&mut ids),
            name: DisplayName::from(&number),
            number,
            devices: vec![Device {
                id: DeviceId::parse(id).unwrap(),
                kind: DeviceKind::Desk,
                digest: Some(SipDigest::parse(digest).unwrap()),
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
        extensions: vec![
            extension("101", ANNA.id, DIGEST),
            extension("102", BEN.id, bens_digest),
        ],
        trunks: match has_lines {
            true => vec![line(), line_that_signs_in()],
            false => Vec::new(),
        },
        ..Site::empty(DatabaseId::generate(&mut Repeatable::new(1)))
    })
}

fn new_sip(site: Arc<Site>) -> Sip {
    let settings = Settings {
        office: "192.168.1.2:5060".parse().unwrap(),
        public: Some([198, 51, 100, 7].into()),
        local: vec![local()],
        emergency_without_sign_in: true,
        signs_in: true,
    };
    Sip::new(settings, site, Box::new(Repeatable::new(7)))
}

struct World {
    sip: Sip,
    site: Arc<Site>,
    now: Duration,
    /// All that the exchange has heard of, the newest last.
    legs: Vec<LegId>,
    /// Those that the phones got last. A newer one takes the place of an older one.
    headers: BTreeMap<String, String>,
    /// Where phones have shown that they are, by signing something.
    known: BTreeSet<IpAddr>,
    /// The machines of a provider from which a call has come in on a line.
    callers: Vec<Path>,
    /// Where the request comes from that is looked at now.
    from: Option<IpAddr>,
    /// Where the last packet went, and whether it was a reply.
    path: Path,
    is_reply: bool,
    /// Whether phones reply when they are asked whether they are there.
    phones_say_yes: bool,
    /// The number of the step, so that nothing comes twice by accident.
    n: u32,
}

impl World {
    fn new() -> Self {
        let site = site(DIGEST, true);
        let mut world = Self {
            sip: new_sip(site.clone()),
            site,
            now: Duration::from_secs(1000),
            legs: Vec::new(),
            headers: BTreeMap::new(),
            known: BTreeSet::new(),
            callers: Vec::new(),
            from: None,
            path: at(BEN.at),
            is_reply: false,
            phones_say_yes: true,
            n: 0,
        };
        world.begin();
        world.restore(vec![Registration {
            device: DeviceId::parse(BEN.id).unwrap(),
            contact: format!("sip:ben@{}", BEN.at).into(),
            address: BEN.at.parse().unwrap(),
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
            let names_the_call = String::from_utf8_lossy(packet).contains("\r\nX-Rusterisk-Call: ");
            if is_provider(*path) {
                // Each of its machines gets replies. What we begin goes to its server, and in a
                // call that one of its machines has begun, to that machine.
                let is_reply = packet.starts_with(b"SIP/2.0 ");
                let servers = [on_the_line(SERVER), on_the_other_line(SERVER)];
                // A machine says in its messages on which of its ports it wants to hear.
                let has_called = |caller: &Path| match (*caller, *path) {
                    (Path::Udp { socket: a, .. }, Path::Udp { socket: b, .. }) => {
                        a == b && is_same_machine(*caller, *path)
                    }
                    _ => false,
                };
                let is_right =
                    is_reply || servers.contains(path) || self.callers.iter().any(has_called);
                assert!(is_right, "a request for {path:?}");
                assert!(!names_the_call, "a provider hears how we name a call");
                self.remember(*path, packet);
                continue;
            }
            assert!(is_in_office(*path), "a packet for {path:?}");
            let to = ip(*path);
            let is_known = to.is_some_and(|to| self.known.contains(&to));
            assert!(
                is_known || to == from,
                "nobody at {path:?} has said anything"
            );
            // Only the replies to a request with a signature name the call.
            self.known.extend(to.filter(|_| names_the_call));
            if let Some(reply) = yes(packet).filter(|_| self.phones_say_yes) {
                replies.push((*path, reply));
                continue;
            }
            if !is_same_machine(*path, at(STRANGER)) {
                self.remember(*path, packet);
            }
        }
        for event in &out.events {
            match event {
                SignalEvent::Called { leg, .. } => {
                    assert!(!self.legs.contains(leg), "{leg:?} came twice");
                    self.legs.push(*leg);
                }
                SignalEvent::Registered { address, .. } => {
                    self.known.insert(*address);
                }
                _ => {}
            }
        }
        for (path, reply) in replies {
            self.receive(path, reply.as_bytes());
        }
        out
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

    fn step(&mut self, input: &mut Unstructured<'_>) -> arbitrary::Result<()> {
        self.n += 1;
        match input.int_in_range(0..=9u8)? {
            0 => {
                let path = place(input)?;
                let bytes = some_bytes(input, 2000)?;
                self.receive(path, bytes);
            }
            1 => {
                let millis = *input.choose(&[10, 500, 4_000, 40_000, 400_000])?;
                self.wait(Duration::from_millis(millis));
            }
            2 => self.look_after(input)?,
            3..=5 => self.order(input)?,
            _ => {
                let (mut path, message) = self.message(input)?;
                let mut message = message.into_bytes();
                if input.ratio(1u8, 8u8)? {
                    path = place(input)?;
                }
                if input.ratio(1u8, 2u8)? {
                    spoil(&mut message, input)?;
                }
                self.receive(path, &message);
            }
        }
        Ok(())
    }

    fn receive(&mut self, path: Path, bytes: &[u8]) {
        self.from = ip(path);
        let out = self.act(|sip, now, out| sip.received(now, path, bytes, out));
        if let Path::Udp { socket, .. } = path
            && is_provider(path)
        {
            // Each line has its own port. A call that comes in there is that line's, and never a
            // phone's or another line's.
            let line = Caller::Trunk(TrunkId(socket.into()));
            let is_of_a_phone = |event: &SignalEvent| match event {
                SignalEvent::Called { from, .. } => *from != line,
                SignalEvent::Registered { .. } | SignalEvent::Unregistered { .. } => true,
                _ => false,
            };
            assert!(
                !out.events.iter().any(is_of_a_phone),
                "a provider did what only a phone can do"
            );
            assert!(out.packets.iter().all(|(to, _)| is_provider(*to)));
            let has_called = |event: &SignalEvent| matches!(event, SignalEvent::Called { .. });
            if out.events.iter().any(has_called) && !self.callers.contains(&path) {
                self.callers.push(path);
            }
        } else if !is_in_office(path) {
            assert!(out == Out::default(), "someone outside got in");
        }
        if path == at(STRANGER) {
            assert!(out.events.is_empty(), "a stranger did something");
            let is_back = |(to, _): &(Path, Vec<u8>)| is_same_machine(*to, path);
            assert!(out.packets.iter().all(is_back));
            let length: usize = out.packets.iter().map(|(_, packet)| packet.len()).sum();
            assert!(length <= 2 * bytes.len(), "a long reply to a stranger");
        }
    }

    /// Goes from one timer to the next, as the engine does.
    fn wait(&mut self, time: Duration) {
        let end = self.now + time;
        while let Some(next) = self.sip.next_due().filter(|next| *next <= end) {
            self.now = next;
            self.act(|sip, now, out| sip.due(now, out));
        }
        self.now = end;
    }

    // What the phones say.

    /// A good message, and where it comes from.
    fn message(&self, input: &mut Unstructured<'_>) -> arbitrary::Result<(Path, String)> {
        let (path, head) = match input.int_in_range(0..=2u8)? {
            0 => {
                let phone = *input.choose(&[ANNA, BEN])?;
                let (method, uri) = *input.choose(&[
                    ("REGISTER", "sip:192.168.1.2"),
                    ("INVITE", "sip:102@192.168.1.2"),
                    ("INVITE", "sip:000@192.168.1.2"),
                    ("INVITE", "sip:000#@192.168.1.2?x=y"),
                    ("INVITE", "urn:service:sos"),
                    ("OPTIONS", "sip:192.168.1.2"),
                ])?;
                let via = *input.choose(&phone.vias)?;
                let contacts = *input.choose(&[1, 1, 1, 0, 2])?;
                let head = self.begins(phone, method, uri, via, contacts);
                (at(phone.at), head)
            }
            1 => {
                let methods = ["INVITE", "ACK", "BYE", "CANCEL", "INFO", "REFER", "NOTIFY"];
                let method = *input.choose(&methods)?;
                let phone = *input.choose(&[ANNA, BEN])?;
                let via = *input.choose(&phone.vias)?;
                let contact = *input.choose(&CONTACTS)?;
                let mut head = self.goes_on(method, via, contact);
                if method == "REFER" {
                    head += &self.signature(phone.id, method, "sip:192.168.1.2");
                    head += &self.goes_to(input.choose(&["103", "000", "anna"])?, input)?;
                }
                (self.other_end(input)?, head)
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
                    "423 Interval Too Brief",
                    "503 Service Unavailable",
                ])?;
                let contact = *input.choose(&CONTACTS)?;
                let more = *input.choose(&[
                    "",
                    "Expires: 60\r\n",
                    "Expires: 0\r\n",
                    "Min-Expires: 600\r\n",
                    "Retry-After: 99999999999999999999\r\n",
                    "WWW-Authenticate: Digest realm=\"a\", nonce=\"b\"\r\n",
                    "WWW-Authenticate: Digest realm=\"a\", nonce=\"b\", stale=true\r\n",
                ])?;
                let head = self.replies(status, contact) + more;
                (self.other_end(input)?, head)
            }
        };
        let body = match input.int_in_range(0..=4u8)? {
            0 | 1 => format!("Content-Type: application/sdp\r\n\r\n{SDP}"),
            2 => format!("Content-Type: multipart/mixed;boundary=x\r\n\r\n{PARTS}"),
            _ => "Content-Length: 0\r\n\r\n".to_owned(),
        };
        Ok((path, head + &body))
    }

    /// To whom a phone gives its call, or with which other one it joins that.
    fn goes_to(&self, number: &str, input: &mut Unstructured<'_>) -> arbitrary::Result<String> {
        let sub = *input.choose(&["", "", "Refer-Sub: false\r\n"])?;
        if input.ratio(1u8, 2u8)? {
            return Ok(format!("Refer-To: <sip:{number}@192.168.1.2>\r\n{sub}"));
        }
        let tag = |name| {
            let (_, tag) = self.header(name).split_once(";tag=").unwrap_or_default();
            tag
        };
        let (call, from, to) = (self.header("Call-ID"), tag("From"), tag("To"));
        Ok(format!(
            "Refer-To: <sip:{number}@192.168.1.2?Replaces={call};to-tag={to};from-tag={from}>\r\n\
             {sub}"
        ))
    }

    /// Whoever got the last packet, or another machine of the same provider.
    fn other_end(&self, input: &mut Unstructured<'_>) -> arbitrary::Result<Path> {
        match is_provider(self.path) && input.ratio(1u8, 4u8)? {
            true => {
                let line = *input.choose(&[on_the_line as fn(&str) -> Path, on_the_other_line])?;
                Ok(line(MACHINE))
            }
            false => Ok(self.path),
        }
    }

    fn begins(&self, phone: Phone, method: &str, uri: &str, via: &str, contacts: usize) -> String {
        let (Phone { id, at, .. }, n) = (phone, self.n);
        let signature = self.signature(id, method, uri);
        let contacts = format!("Contact: <sip:{id}@{at}>\r\n").repeat(contacts);
        format!(
            "{method} {uri} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {via};branch=z9hG4bK{n}\r\n\
             Max-Forwards: 70\r\n\
             From: \"A phone\" <sip:{id}@192.168.1.2>;tag=phone{n}\r\n\
             To: <sip:{id}@192.168.1.2>\r\n\
             Call-ID: {n}@{at}\r\n\
             CSeq: {n} {method}\r\n\
             User-Agent: Example T{n}\r\n\
             {contacts}{signature}"
        )
    }

    /// Nothing as long as no phone has got a challenge.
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

    /// A request in the call that the last packet belongs to.
    fn goes_on(&self, method: &str, via: &str, contact: &str) -> String {
        // In a request of ours, the phone is the one that it was sent to.
        let (phone, office) = match self.is_reply {
            true => ("From", "To"),
            false => ("To", "From"),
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
                let via = format!("SIP/2.0/UDP {via};branch=z9hG4bK{n}");
                (via, n.to_string())
            }
        };
        format!(
            "{method} sip:192.168.1.2 SIP/2.0\r\n\
             Via: {via}\r\n\
             From: {}\r\n\
             To: {}\r\n\
             Call-ID: {}\r\n\
             CSeq: {number} {method}\r\n\
             Contact: <sip:phone@{contact}>\r\n",
            self.header(phone),
            self.header(office),
            self.header("Call-ID"),
        )
    }

    /// To the last request that a phone got. If `To` has a tag already, that is the one that counts.
    fn replies(&self, status: &str, contact: &str) -> String {
        format!(
            "SIP/2.0 {status}\r\n\
             Via: {}\r\n\
             From: {}\r\n\
             To: {};tag=phone\r\n\
             Call-ID: {}\r\n\
             CSeq: {}\r\n\
             Contact: <sip:phone@{contact}>\r\n",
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
            let lane = *input.choose(&[Lane::Ordinary, Lane::Emergency])?;
            let is_out = input.ratio(1u8, 2u8)?;
            self.call(lane, is_out, sdp);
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
                    number: Some("000".into()),
                    name: Some("NOT CONNECTED".into()),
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

    /// `is_out`: on the line. Otherwise it is a call to Ben.
    fn call(&mut self, lane: Lane, is_out: bool, sdp: Sdp) {
        let leg = LegId {
            maker: Maker::Exchange,
            lane,
            n: self.n.into(),
        };
        self.legs.push(leg);
        let number = match lane {
            Lane::Emergency => {
                let help = Dialled::parse("000").and_then(|dialled| dialled.emergency());
                ToSend::Emergency(help.unwrap())
            }
            Lane::Ordinary => ToSend::Number(FullNumber::parse("+61491570156").unwrap()),
        };
        let to = match is_out {
            true => Destination::Trunk {
                trunk: TrunkId(1),
                number,
            },
            false => Destination::Contact {
                device: DeviceId::parse(BEN.id).unwrap(),
                contact: ContactId(1),
            },
        };
        let order = SignalOrder::Call {
            leg,
            record: RecordId::generate(&mut Repeatable::new(5)),
            to,
            shown: Shown {
                number: Some("101".into()),
                name: None,
            },
            call: None,
            may_be_help: false,
            sdp,
        };
        self.act(|sip, now, out| sip.order(now, order, out));
    }

    fn look_after(&mut self, input: &mut Unstructured<'_>) -> arbitrary::Result<()> {
        match input.int_in_range(0..=6u8)? {
            0 => self.sip.take(NewCalls::All),
            1 => {
                let few = [NewCalls::CallsBack, NewCalls::OnlyForHelp];
                self.sip.take(*input.choose(&few)?);
            }
            6 => {
                let last = *input.choose(&[None, Some(7u8), Some(8)])?;
                let address = last.map(|last| [198, 51, 100, last].into());
                self.act(|sip, now, _| sip.public(now, address));
            }
            5 => self.phones_say_yes = !self.phones_say_yes,
            2 => {
                let digest = *input.choose(&[DIGEST, ANOTHER_DIGEST])?;
                self.site = site(digest, input.ratio(3u8, 4u8)?);
                let site = self.site.clone();
                self.act(|sip, now, out| sip.site(now, site, out));
            }
            3 => {
                // A restart. All calls are lost, and no phone is.
                let kept = self.sip.registrations(self.moment());
                self.sip = new_sip(self.site.clone());
                self.legs.clear();
                self.known.clear();
                self.begin();
                self.restore(kept.clone());
                assert_eq!(self.sip.registrations(self.moment()), kept);
                let phones = self.sip.phones(self.moment());
                assert_eq!(phones.len(), kept.len());
                assert!(
                    phones
                        .iter()
                        .all(|it| matches!(it.address, Where::Direct(at) if local().contains(at)))
                );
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

    /// Ends every call. Some time later, nothing may be left of any of them.
    fn finish(&mut self) {
        for leg in self.legs.clone() {
            let why = Cause::HungUp;
            let order = SignalOrder::End { leg, why };
            self.act(|sip, now, out| sip.order(now, order, out));
        }
        // Those that reply would only stay longer, and take most of the time that a run has.
        self.phones_say_yes = false;
        // A line is asked for as long as it is there.
        let site = site(DIGEST, false);
        self.act(|sip, now, out| sip.site(now, site, out));
        self.wait(LONG);
        assert_eq!(self.sip.next_due(), None, "something stays for ever");
        let left = self.sip.legs(Lane::Ordinary) + self.sip.legs(Lane::Emergency);
        assert_eq!(left, 0, "a leg is still there");
    }
}
