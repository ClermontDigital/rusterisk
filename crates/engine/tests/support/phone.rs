//! A desk phone that does the least that RFC 3261 asks for, and no more.

use std::{
    cell::RefCell,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    time::Duration,
};

use md5::{Digest, Md5};

use super::{HERE, LONG};

const SDP_TYPE: &str = "Content-Type: application/sdp\r\n";

pub struct Phone {
    pub number: String,
    id: String,
    password: String,
    sip: UdpSocket,
    pub sound: UdpSocket,
    /// The port after it, where the engine reports about the sound. If another phone had it, that
    /// one would take a report for sound.
    reports: UdpSocket,
    engine: SocketAddr,
    /// Makes every branch and every call a new one.
    count: u32,
    /// Every message until now.
    heard: RefCell<String>,
}

/// A request or an answer.
#[derive(Debug, Clone)]
pub struct Message {
    pub start: String,
    headers: Vec<(String, String)>,
    pub body: String,
}

/// What both sides of a call have to repeat in each later message.
#[derive(Debug, Clone)]
pub struct Dialog {
    call: String,
    ours: String,
    theirs: String,
    /// Where the other side wants to be asked.
    target: String,
    sequence: u32,
}

impl Message {
    fn parse(text: &str) -> Self {
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        let mut lines = head.split("\r\n");
        let start = lines.next().unwrap().into();
        let headers = lines.map(|line| {
            let (name, value) = line.split_once(':').unwrap();
            (name.trim().to_lowercase(), value.trim().into())
        });
        Self {
            start,
            headers: headers.collect(),
            body: body.into(),
        }
    }

    pub fn all(&self, name: &str) -> impl Iterator<Item = &str> {
        let found = self.headers.iter().filter(move |(n, _)| n == name);
        found.map(|(_, value)| value.as_str())
    }

    pub fn header(&self, name: &str) -> &str {
        let first = self.all(name).next();
        first.unwrap_or_else(|| panic!("there is no {name} in {self:?}"))
    }

    /// What is between the angle brackets of `Contact`.
    fn contact(&self) -> String {
        let contact = self.header("contact");
        let (_, rest) = contact.split_once('<').unwrap();
        rest.split_once('>').unwrap().0.into()
    }

    /// Where the other side wants to have the sound.
    pub fn sound(&self) -> SocketAddr {
        let line = |start: &str| self.body.lines().find_map(|line| line.strip_prefix(start));
        let address = line("c=IN IP4 ").unwrap();
        let port = line("m=audio ").unwrap().split(' ').next().unwrap();
        format!("{address}:{port}").parse().unwrap()
    }
}

/// The value of one part of a challenge, such as `realm`.
fn part<'a>(challenge: &'a str, name: &str) -> &'a str {
    let parts = challenge.trim_start_matches("Digest").split(',');
    let mut parts = parts.filter_map(|part| part.trim().split_once('='));
    let (_, value) = parts.find(|(n, _)| *n == name).unwrap();
    value.trim_matches('"')
}

fn md5(text: &str) -> String {
    let digest = Md5::digest(text);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The phone with this number has this ID, and this password.
pub fn id_of(number: &str) -> String {
    format!("d{number:0>16}")
}

pub fn password_of(number: &str) -> String {
    format!("example-{number}")
}

fn open(address: Ipv4Addr, port: u16) -> Option<UdpSocket> {
    let socket = UdpSocket::bind((address, port)).ok()?;
    socket.set_read_timeout(Some(LONG)).unwrap();
    Some(socket)
}

/// One port for sound, and the one after it.
fn open_two(address: Ipv4Addr) -> [UdpSocket; 2] {
    let two = |_| {
        let sound = open(address, 0)?;
        let next = sound.local_addr().unwrap().port().checked_add(1)?;
        Some([sound, open(address, next)?])
    };
    (0..100).find_map(two).unwrap()
}

impl Phone {
    /// It can dial anything, so the site of that engine must not have a line. `calls::phone` looks
    /// at that first.
    pub fn new(number: &str, engine: SocketAddr) -> Self {
        Self::at(HERE, number, engine)
    }

    /// With another address of this machine.
    pub fn at(address: Ipv4Addr, number: &str, engine: SocketAddr) -> Self {
        let [sound, reports] = open_two(address);
        Self {
            number: number.into(),
            id: id_of(number),
            password: password_of(number),
            sip: open(address, 0).unwrap(),
            sound,
            reports,
            engine,
            count: 0,
            heard: RefCell::default(),
        }
    }

    pub fn has_sound_at(&mut self, address: Ipv4Addr) {
        [self.sound, self.reports] = open_two(address);
    }

    /// The last report about the sound of a call. Others can come before it.
    pub fn hears_goodbye(&self) {
        const GOODBYE: u8 = 203;
        let mut bytes = [0; 2000];
        loop {
            let (length, _) = self.reports.recv_from(&mut bytes).unwrap();
            let mut parts = &bytes[..length];
            while let [_, kind, high, low, ..] = *parts {
                if kind == GOODBYE {
                    return;
                }
                let words = usize::from(u16::from_be_bytes([high, low]));
                parts = &parts[4 + 4 * words..];
            }
        }
    }

    fn new_word(&mut self) -> String {
        self.count += 1;
        format!("{}-{}", self.id, self.count)
    }

    fn address(&self) -> SocketAddr {
        self.sip.local_addr().unwrap()
    }

    /// The offer or the answer: G.711 A and u.
    pub fn sdp(&self) -> String {
        let sound = self.sound.local_addr().unwrap();
        let (address, port) = (sound.ip(), sound.port());
        format!(
            "v=0\r\no=- 1 1 IN IP4 {HERE}\r\ns=-\r\nc=IN IP4 {address}\r\nt=0 0\r\n\
             m=audio {port} RTP/AVP 8 0\r\na=rtpmap:8 PCMA/8000\r\na=rtpmap:0 PCMU/8000\r\n"
        )
    }

    /// How long it waits for a message from now on.
    pub fn waits(&self, longest: Duration) {
        self.sip.set_read_timeout(Some(longest)).unwrap();
    }

    /// The next message, whatever it is.
    #[track_caller]
    pub fn next(&self) -> Message {
        let mut bytes = [0; 10_000];
        let heard = self.sip.recv_from(&mut bytes);
        let Ok((length, from)) = heard else {
            panic!("{} waits in vain: {heard:?}", self.number);
        };
        assert_eq!(from, self.engine);
        let text = std::str::from_utf8(&bytes[..length]).unwrap();
        self.heard.borrow_mut().push_str(text);
        Message::parse(text)
    }

    pub fn has_heard(&self, text: &str) -> bool {
        self.heard.borrow().contains(text)
    }

    /// The next message has to begin like this. Only a 100 may come before it, or the question
    /// whether the phone is still there. That one gets its answer, as from any phone.
    #[track_caller]
    pub fn expect(&self, start: &str) -> Message {
        loop {
            let message = self.next();
            if message.start.starts_with(start) {
                return message;
            }
            let instead = &message.start;
            if instead.starts_with("OPTIONS ") {
                self.answer(&message, "200 OK", message.header("to"), "");
                continue;
            }
            let number = &self.number;
            assert!(
                instead.starts_with("SIP/2.0 100"),
                "{number}: not {start}, but {instead}"
            );
        }
    }

    pub fn hears_nothing(&self) {
        self.sip.set_nonblocking(true).unwrap();
        let heard = self.sip.recv_from(&mut [0; 1]);
        self.sip.set_nonblocking(false).unwrap();
        assert!(heard.is_err(), "{} heard something", self.number);
    }

    fn send(&self, text: &str) {
        self.sip.send_to(text.as_bytes(), self.engine).unwrap();
    }

    fn request(&self, method: &str, dialog: &Dialog, branch: &str, more: &str, body: &str) {
        let Dialog {
            call,
            ours,
            theirs,
            target,
            sequence,
        } = dialog;
        let (id, address, length) = (&self.id, self.address(), body.len());
        self.send(&format!(
            "{method} {target} SIP/2.0\r\n\
             Via: SIP/2.0/UDP {address};branch=z9hG4bK{branch};rport\r\n\
             Max-Forwards: 70\r\n\
             From: {ours}\r\n\
             To: {theirs}\r\n\
             Call-ID: {call}\r\n\
             CSeq: {sequence} {method}\r\n\
             Contact: <sip:{id}@{address}>\r\n\
             {more}Content-Length: {length}\r\n\r\n{body}"
        ));
    }

    /// Answers a request of the engine. `to` is what it gets as `To`.
    pub fn answer(&self, request: &Message, status: &str, to: &str, body: &str) {
        let vias = request.all("via").map(|via| format!("Via: {via}\r\n"));
        let vias: String = vias.collect();
        let (id, address, length) = (&self.id, self.address(), body.len());
        let [from, call, sequence] = ["from", "call-id", "cseq"].map(|name| request.header(name));
        let kind = if body.is_empty() { "" } else { SDP_TYPE };
        self.send(&format!(
            "SIP/2.0 {status}\r\n{vias}From: {from}\r\nTo: {to}\r\nCall-ID: {call}\r\n\
             CSeq: {sequence}\r\nContact: <sip:{id}@{address}>\r\n\
             {kind}Content-Length: {length}\r\n\r\n{body}"
        ));
    }

    fn proof(&self, challenge: &str, method: &str, target: &str) -> String {
        let (id, realm, nonce) = (&self.id, part(challenge, "realm"), part(challenge, "nonce"));
        let who = md5(&format!("{id}:{realm}:{}", self.password));
        let what = md5(&format!("{method}:{target}"));
        let response = md5(&format!("{who}:{nonce}:00000001:abcdef:auth:{what}"));
        format!(
            "Digest username=\"{id}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{target}\", \
             response=\"{response}\", algorithm=MD5, cnonce=\"abcdef\", nc=00000001, qop=auth"
        )
    }

    fn dialog(&mut self, number: &str, target: String) -> Dialog {
        let (call, tag) = (self.new_word(), self.new_word());
        let engine = self.engine;
        Dialog {
            call,
            ours: format!("<sip:{}@{engine}>;tag={tag}", self.id),
            theirs: format!("<sip:{number}@{engine}>"),
            target,
            sequence: 1,
        }
    }

    pub fn sign_in(&mut self) {
        self.register();
        self.expect("SIP/2.0 200");
    }

    /// The engine does not know this phone, and asks for a password again and again.
    pub fn is_refused(&mut self) {
        self.register();
        self.expect("SIP/2.0 401");
    }

    /// Up to the answer to the password.
    pub fn register(&mut self) {
        let own = self.id.clone();
        let mut dialog = self.dialog(&own, format!("sip:{}", self.engine));
        let expires = "Expires: 300\r\n";
        let branch = self.new_word();
        self.request("REGISTER", &dialog, &branch, expires, "");
        let refused = self.expect("SIP/2.0 401");
        let challenge = refused.header("www-authenticate");
        let proof = self.proof(challenge, "REGISTER", &dialog.target);
        dialog.sequence += 1;
        let more = format!("Authorization: {proof}\r\n{expires}");
        let branch = self.new_word();
        self.request("REGISTER", &dialog, &branch, &more, "");
    }

    /// Up to the moment when the call is signed and on its way.
    pub fn call(&mut self, number: &str) -> Dialog {
        let mut dialog = self.call_to(number);
        let challenge = self.is_challenged(&dialog);
        dialog.sequence += 1;
        self.sign(&dialog, &challenge);
        dialog
    }

    /// What the engine wants to have signed for a call. That holds for a few minutes.
    pub fn challenge(&mut self, number: &str) -> String {
        let dialog = self.call_to(number);
        self.is_challenged(&dialog)
    }

    /// Begins with a call that is signed, with a challenge from before.
    pub fn call_with(&mut self, number: &str, challenge: &str) -> Dialog {
        let dialog = self.call_to(number);
        self.sign(&dialog, challenge);
        dialog
    }

    fn call_to(&mut self, number: &str) -> Dialog {
        self.dialog(number, format!("sip:{number}@{}", self.engine))
    }

    fn is_challenged(&mut self, dialog: &Dialog) -> String {
        let branch = self.new_word();
        self.request("INVITE", dialog, &branch, SDP_TYPE, &self.sdp());
        let refused = self.expect("SIP/2.0 401");
        let mut ended = dialog.clone();
        ended.theirs = refused.header("to").into();
        self.request("ACK", &ended, &branch, "", "");
        refused.header("www-authenticate").into()
    }

    fn sign(&mut self, dialog: &Dialog, challenge: &str) {
        let proof = self.proof(challenge, "INVITE", &dialog.target);
        let more = format!("Authorization: {proof}\r\n{SDP_TYPE}");
        let branch = self.new_word();
        self.request("INVITE", dialog, &branch, &more, &self.sdp());
    }

    /// Our call has just been refused: says that it has heard so.
    pub fn accept_refusal(&mut self, dialog: &Dialog, refused: &Message) {
        let mut ended = dialog.clone();
        ended.theirs = refused.header("to").into();
        // The same branch as the call itself, which was the last new word.
        let branch = format!("{}-{}", self.id, self.count);
        self.request("ACK", &ended, &branch, "", "");
    }

    /// Our call was answered: says so, and knows from then on whom it talks to.
    pub fn confirm(&mut self, dialog: &mut Dialog, answer: &Message) {
        dialog.theirs = answer.header("to").into();
        dialog.target = answer.contact();
        let branch = self.new_word();
        self.request("ACK", dialog, &branch, "", "");
    }

    /// The other side of a call that came in, and what `answer` needs as `To`.
    pub fn called(&mut self, invite: &Message) -> (Dialog, String) {
        let to = format!("{};tag={}", invite.header("to"), self.new_word());
        let dialog = Dialog {
            call: invite.header("call-id").into(),
            ours: to.clone(),
            theirs: invite.header("from").into(),
            target: invite.contact(),
            sequence: 1,
        };
        (dialog, to)
    }

    pub fn hang_up(&mut self, dialog: &mut Dialog) {
        dialog.sequence += 1;
        let branch = self.new_word();
        self.request("BYE", dialog, &branch, "", "");
        self.expect("SIP/2.0 200");
    }

    /// The other side ends the call.
    pub fn is_hung_up(&self) {
        let bye = self.expect("BYE ");
        self.answer(&bye, "200 OK", bye.header("to"), "");
    }
}
