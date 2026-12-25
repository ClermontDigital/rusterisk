//! A made-up provider at the other end of a phone line, and whoever talks there.
//!
//! It is written from RFC 3261 and from the table in "How a line talks to its provider" in
//! `docs/ARCHITECTURE.md`, and never with a part of `crates/sip`. It signs the engine in, asks for
//! passwords, looks at every number that is called or shown, and passes the call on to a `Phone`
//! that stands for everybody outside. It complains about everything that a real provider could
//! refuse, or that nobody outside the office should learn.
//!
//! It belongs to no telephone network. It knows 000, 106 and numbers that nobody has, and complains
//! about every other one.
//!
//! What providers do differently is in `Moods`, with the reason why a provider would do that.

use std::{net::SocketAddr, time::Duration};

use link::{NumberFormat, ShownIn, Trunk};
use types::{Random, Repeatable};

use crate::{
    message::{Message, Start, address, in_challenge, parameter, tag},
    phone::{GIVE_UP, Login, Phone, T1, T2, hash, set, word},
};

/// The first of the people outside. Phones of the office count from 0.
const FIRST_OUTSIDE: u16 = 1000;
/// How long the engine asks to be signed in, by the contract.
const ASKED_SECONDS: u32 = 120;
/// Some networks lose longer packets, by the contract.
const LONGEST_CALL: usize = 1300;

/// Numbers that nobody has: the Australian ones that are kept for films and books, up to the last
/// digits that differ.
const NOBODYS: [&str; 6] = [
    "+6125550",
    "+6135550",
    "+6175550",
    "+6185550",
    "+61491570",
    "+611300975707",
];

/// What a line is like at its other end: the line as the site has it, and where its provider is.
/// The line gets the next free port.
pub struct Provider {
    pub line: Trunk,
    pub address: SocketAddr,
    pub moods: Moods,
}

/// What it wants to have signed. RFC 3261, 22 leaves that to each server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// It knows the line by its address, or believes everybody.
    Nothing,
    /// New calls. A `REGISTER` is always asked for.
    Calls,
    /// Also what comes later in a call: a `BYE`, or an `INVITE` that holds it.
    Everything,
}

/// How long one of its challenges is good for (RFC 7616, 3.3 and 5.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nonces {
    /// For every request of the line, as long as the count goes up. A call can sign with the count of
    /// another one, and then this asks once more with a new one and says that the old one is over.
    Kept,
    /// For one request. The next one gets a new challenge.
    Once,
    /// It never takes any, and says each time that it was too old. Supposed: two servers behind one
    /// address that do not know each other's.
    AlwaysStale,
    /// It asks once more as if nothing was signed. So the password is wrong.
    Refused,
}

/// Where a call to the office says which number was called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Names {
    /// In the first line, as RFC 3261, 8.1.1.1 has it.
    Target,
    /// Only in `To`. The first line has what the line has said in `Contact` (RFC 3261, 10.3 and
    /// 16.5, for a line that has signed in).
    To,
    /// Nowhere, because it has only one number for the line. Supposed.
    Nowhere,
}

#[derive(Debug, Clone)]
pub struct Moods {
    pub asks: Asks,
    /// 407 like a proxy, or 401 like a server that takes the call itself (RFC 3261, 22.2, 22.3).
    pub asks_with: u16,
    pub nonces: Nonces,
    /// Each of these wants a signature of its own, and asks for it once the one before has got its.
    /// A call that passes two servers can meet two (RFC 3261, 22.3).
    pub realms: Vec<&'static str>,
    /// 100 before its challenge, so that the call does not come again meanwhile (RFC 3261, 16.2).
    pub tries_first: bool,
    /// 423 for less than this (RFC 3261, 10.2.8).
    pub least_seconds: Option<u32>,
    /// In place of what was asked for. The registrar decides (RFC 3261, 10.3).
    pub grants: Option<u32>,
    /// To a question outside of a call (RFC 3261, 11.2). `None`: it says nothing. Supposed: a
    /// firewall that lets only calls through.
    pub says_it_is_there: Option<u16>,
    /// It takes no call and says this, after the signature. RFC 3261, 21.5.4 has 503 for a server
    /// that has no room.
    pub refuses_calls: Option<u16>,
    /// It takes nobody in and says this.
    pub refuses_to_sign_in: Option<u16>,
    /// Nothing comes back, whatever arrives.
    pub is_silent: bool,
    pub names: Names,
    /// How it writes the numbers of its own calls.
    pub writes: NumberFormat,
}

impl Default for Moods {
    fn default() -> Self {
        Self {
            asks: Asks::Calls,
            asks_with: 407,
            nonces: Nonces::Once,
            realms: vec!["phones.example"],
            tries_first: true,
            least_seconds: None,
            grants: None,
            says_it_is_there: Some(200),
            refuses_calls: None,
            refuses_to_sign_in: None,
            is_silent: false,
            names: Names::Target,
            writes: NumberFormat::National,
        }
    }
}

/// A call of the office, as this has read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Called {
    /// `+61491570156`, or `000`.
    pub number: String,
    /// The number that whoever is called sees. `None`: it is hidden.
    pub shown: Option<String>,
    pub name: Option<String>,
    pub is_signed: bool,
}

struct SignedIn {
    contact: String,
    until: Duration,
}

struct Nonce {
    text: String,
    realm: &'static str,
    /// How often it was used.
    count: u32,
    is_over: bool,
}

/// A request that this has answered by itself.
struct Got {
    branch: String,
    method: String,
    reply: Vec<u8>,
    /// A refusal of an `INVITE` comes again until the `ACK` is here (RFC 3261, 17.2.1).
    next: Option<Duration>,
    wait: Duration,
    until: Duration,
}

pub struct Line {
    /// What both sides have agreed on.
    pub terms: Trunk,
    pub address: SocketAddr,
    /// Where it sees the engine.
    engine: SocketAddr,
    pub moods: Moods,
    /// Whoever is called there, and whoever calls from there.
    pub people: Phone,
    /// The numbers of this line, `+61755501234`.
    numbers: Vec<String>,
    /// What nobody outside may read.
    secrets: Vec<String>,
    signed_in: Option<SignedIn>,
    nonces: Vec<Nonce>,
    /// `Call-ID` and number of the last `REGISTER`.
    last_sign_in: Option<(String, u64)>,
    got: Vec<Got>,
    /// What people have got from here once it was signed: the branch and the kind of request.
    passed_on: Vec<(String, String)>,
    pub called: Vec<Called>,
    /// How often it was asked for a sign-in, or whether it is there.
    pub sign_ins: u32,
    pub questions: u32,
    /// How many empty packets came that only keep the way open.
    pub kept_open: u32,
    random: Repeatable,
    pub out: Vec<(u16, SocketAddr, Vec<u8>)>,
    pub complaints: Vec<String>,
}

/// What has become of a new request.
enum Fate {
    /// People get it.
    PassOn,
    Done,
}

/// What the signature of a request is worth.
enum Signature {
    Good,
    /// There is none for this realm.
    Missing(&'static str),
    /// It is right, but for a challenge of this realm that is over.
    Stale(&'static str),
}

impl Line {
    /// `n`: which line, counted from 0.
    pub fn new(
        n: usize,
        provider: Provider,
        engine: SocketAddr,
        numbers: Vec<String>,
        secrets: Vec<String>,
        seed: u64,
    ) -> Self {
        let mut random = Repeatable::new(seed);
        let mut bytes = [0; 8];
        random.fill(&mut bytes);
        let who = FIRST_OUTSIDE + u16::try_from(n).expect("not that many lines");
        let login = Login {
            user: format!("outside-{n}"),
            password: String::new(),
        };
        let seed = u64::from_le_bytes(bytes);
        let mut people = Phone::new(who, login, provider.address, engine, seed);
        people.is_behind_provider = true;
        Self {
            terms: provider.line,
            address: provider.address,
            engine,
            moods: provider.moods,
            people,
            numbers,
            secrets,
            signed_in: None,
            nonces: Vec::new(),
            last_sign_in: None,
            got: Vec::new(),
            passed_on: Vec::new(),
            called: Vec::new(),
            sign_ins: 0,
            questions: 0,
            kept_open: 0,
            random,
            out: Vec::new(),
            complaints: Vec::new(),
        }
    }

    pub fn is_signed_in(&self, now: Duration) -> bool {
        self.signed_in.as_ref().is_some_and(|it| now < it.until)
    }

    /// Somebody outside calls a number of the office. `from`: `+61491570156`, or `None` for one who
    /// hides it. Returns which call of these people it is.
    pub fn call_in(&mut self, now: Duration, from: Option<&str>, number: &str) -> usize {
        let format = self.moods.writes;
        let writes = |number: &str| write(format, number);
        let ours = match (&self.terms.sign_in, &self.signed_in) {
            // It has nowhere to send the call to before that.
            (Some(it), None) if it.register => {
                self.complain(now, "nobody is signed in for this call", b"");
                format!("sip:nobody@{}", self.engine)
            }
            (_, Some(signed_in)) => signed_in.contact.clone(),
            (_, None) => format!("sip:rusterisk@{}", self.engine),
        };
        let host = self.host();
        let line = self.name();
        let (uri, to) = match self.moods.names {
            Names::Target => {
                let uri = format!("sip:{}@{}", writes(number), self.engine);
                (uri.clone(), uri)
            }
            Names::To => (ours, format!("sip:{}@{host}", writes(number))),
            Names::Nowhere => (ours, format!("sip:{line}@{host}")),
        };
        let more = |name: &str, value: String| (name.to_owned(), value);
        let (from, more) = match from {
            Some(from) => {
                let from = format!("<sip:{}@{host}>", writes(from));
                (from.clone(), vec![more("P-Asserted-Identity", from)])
            }
            // The provider still knows who calls, and says so only to those that it trusts
            // (RFC 3323, RFC 3325).
            None => {
                let from = "\"Anonymous\" <sip:anonymous@anonymous.invalid>".to_owned();
                (from, vec![more("Privacy", "id".to_owned())])
            }
        };
        let to = format!("<{to}>");
        self.people.dial_as(now, uri, (&from, &to), more)
    }

    // --- What comes ---

    pub fn received(&mut self, now: Duration, from: SocketAddr, bytes: &[u8]) {
        if bytes == b"\r\n\r\n" {
            self.kept_open += 1;
            return;
        }
        let text = String::from_utf8_lossy(bytes).into_owned();
        if let Some(secret) = self.secrets.iter().find(|it| text.contains(&***it)) {
            let what = format!("nobody outside may read {secret:?}");
            self.complain(now, &what, bytes);
        }
        if self.moods.is_silent {
            return self.says_nothing(bytes);
        }
        let message = match Message::read(bytes) {
            Ok(message) => message,
            Err(why) => return self.complain(now, &why, bytes),
        };
        if from != self.engine {
            self.complain(now, &format!("a message from {from}"), bytes);
        }
        let fate = match &message.start {
            Start::Reply { .. } => Ok(Fate::PassOn),
            Start::Request { .. } if self.is_repeated(&message) => Ok(Fate::Done),
            Start::Request { .. } => self.asked(now, &message, bytes.len()),
        };
        match fate {
            Ok(Fate::Done) => {}
            Ok(Fate::PassOn) => self.people.received(now, from, bytes),
            Err(why) => self.complain(now, &why, bytes),
        }
    }

    /// Counts all the same how often it was asked for a sign-in, each with all its copies once.
    fn says_nothing(&mut self, bytes: &[u8]) {
        let Ok(message) = Message::read(bytes) else {
            return;
        };
        let number = message.cseq().map_or(0, |(number, _)| number);
        let sign_in = Some((message.need("Call-ID").to_owned(), number));
        if message.method() == "REGISTER" && sign_in != self.last_sign_in {
            self.last_sign_in = sign_in;
            self.sign_ins += 1;
        }
    }

    pub fn next_due(&self) -> Option<Duration> {
        let own = self.got.iter().map(|got| {
            let next = got.next.unwrap_or(got.until);
            next.min(got.until)
        });
        own.chain(self.people.next_due()).min()
    }

    pub fn due(&mut self, now: Duration) {
        self.got.retain(|got| now < got.until);
        let mut again = Vec::new();
        for got in &mut self.got {
            if got.next.is_some_and(|next| next <= now) {
                got.wait = (got.wait * 2).min(T2);
                got.next = Some(now + got.wait);
                again.push(got.reply.clone());
            }
        }
        for reply in again {
            self.post(reply);
        }
        self.people.due(now);
    }

    /// Whether this has answered it already. Then the same reply goes out again. What people have
    /// got before, they get again.
    fn is_repeated(&mut self, message: &Message) -> bool {
        let (branch, method) = (message.branch().unwrap_or_default(), message.method());
        let mut of_branch = self.got.iter_mut().filter(|got| got.branch == branch);
        // The `ACK` of a refusal has the branch of its `INVITE` (RFC 3261, 17.1.1.3).
        if method == "ACK" {
            let refused = of_branch.find(|got| got.method == "INVITE");
            return refused.map(|got| got.next = None).is_some();
        }
        let reply = of_branch.find(|got| got.method == method);
        let reply = reply.map(|got| got.reply.clone());
        let is_known = reply.is_some();
        if let Some(reply) = reply {
            self.post(reply);
        }
        is_known
    }

    fn asked(&mut self, now: Duration, message: &Message, bytes: usize) -> Result<Fate, String> {
        let is_later = tag(message.need("To")).is_some();
        let which = (
            message.branch().unwrap_or_default().to_owned(),
            message.method().to_owned(),
        );
        // It comes again because the reply was lost. The signature was good before.
        if self.passed_on.contains(&which) {
            return Ok(Fate::PassOn);
        }
        let fate = match message.method() {
            "REGISTER" => self.signs_in(now, message),
            "OPTIONS" if !is_later => {
                self.questions += 1;
                if let Some(code) = self.moods.says_it_is_there {
                    self.reply(now, message, code, Vec::new());
                }
                Ok(Fate::Done)
            }
            "INVITE" if !is_later => self.is_called(now, message, bytes),
            // Never an `ACK` or a `CANCEL`: nobody can ask for a signature there (RFC 3261, 22.1).
            "INVITE" | "BYE" if self.moods.asks == Asks::Everything => {
                self.is_let_through(now, message)
            }
            // It wants to take back what this has refused by now (RFC 3261, 9.2).
            "CANCEL" => {
                let branch = message.branch();
                let mut refused = self.got.iter();
                if refused.any(|got| Some(&*got.branch) == branch) {
                    self.reply(now, message, 200, Vec::new());
                    return Ok(Fate::Done);
                }
                Ok(Fate::PassOn)
            }
            _ => Ok(Fate::PassOn),
        }?;
        if matches!(fate, Fate::PassOn) {
            self.passed_on.push(which);
        }
        Ok(fate)
    }

    /// The engine has begun anew. Then its `REGISTER` has another `Call-ID` (RFC 3261, 10.2).
    pub fn engine_begins_anew(&mut self) {
        self.last_sign_in = None;
    }

    // --- Signing in ---

    fn signs_in(&mut self, now: Duration, message: &Message) -> Result<Fate, String> {
        self.sign_ins += 1;
        let sign_in = self.terms.sign_in.as_ref();
        if !sign_in.is_some_and(|it| it.register) {
            return Err("nobody signs in for this line".into());
        }
        let host = self.host();
        let ours = format!("sip:{}@{host}", self.name());
        let uri = format!("sip:{}", self.host_and_port());
        expect("the address of a REGISTER", target(message), &uri)?;
        for name in ["From", "To"] {
            expect(name, address(message.need(name)), &ours)?;
        }
        let contact = format!("sip:rusterisk@{}", self.engine);
        expect("Contact", address(message.need("Contact")), &contact)?;
        // RFC 3261, 10.2: always the same `Call-ID`, and a number that goes up.
        let (id, number) = (message.need("Call-ID"), message.cseq().map_or(0, |it| it.0));
        if let Some((last_id, last)) = &self.last_sign_in {
            expect("Call-ID", id, last_id)?;
            if number <= *last {
                return Err(format!("the number {number} after {last}"));
            }
        }
        self.last_sign_in = Some((id.to_owned(), number));
        let seconds: u32 = message.need("Expires").parse().map_err(|_| "no Expires")?;
        let least = self.moods.least_seconds.unwrap_or(ASKED_SECONDS);
        if ![0, ASKED_SECONDS, least].contains(&seconds) {
            return Err(format!("it wants to be signed in for {seconds} s"));
        }

        if let Some(code) = self.moods.refuses_to_sign_in {
            self.reply(now, message, code, Vec::new());
            return Ok(Fate::Done);
        }
        match self.signature(message, "Authorization")? {
            Signature::Good => {}
            missing => {
                self.challenge(now, message, 401, &missing);
                return Ok(Fate::Done);
            }
        }
        if seconds > 0 && seconds < least {
            let least = ("Min-Expires".to_owned(), least.to_string());
            self.reply(now, message, 423, vec![least]);
            return Ok(Fate::Done);
        }
        let granted = match seconds {
            0 => 0,
            _ => self.moods.grants.unwrap_or(seconds),
        };
        let until = now + Duration::from_secs(granted.into());
        self.signed_in = (granted > 0).then(|| SignedIn {
            contact: contact.clone(),
            until,
        });
        let ours = (
            "Contact".to_owned(),
            format!("<{contact}>;expires={granted}"),
        );
        let more = if granted > 0 { vec![ours] } else { Vec::new() };
        self.reply(now, message, 200, more);
        Ok(Fate::Done)
    }

    // --- A new call of the office ---

    fn is_called(
        &mut self,
        now: Duration,
        message: &Message,
        bytes: usize,
    ) -> Result<Fate, String> {
        let mut called = self.read_call(message)?;
        let is_for_help = ["000", "106"].contains(&&*called.number);
        if bytes > LONGEST_CALL && !is_for_help {
            return Err(format!("a call of {bytes} bytes"));
        }
        let wants_a_signature = self.moods.asks != Asks::Nothing;
        if wants_a_signature {
            let fate = self.is_let_through(now, message)?;
            if matches!(fate, Fate::Done) {
                return Ok(fate);
            }
        }
        called.is_signed = wants_a_signature;
        self.called.push(called);
        if let Some(code) = self.moods.refuses_calls {
            self.reply(now, message, code, Vec::new());
            return Ok(Fate::Done);
        }
        Ok(Fate::PassOn)
    }

    /// Reads who is called and what they see, by the table of the contract.
    fn read_call(&self, message: &Message) -> Result<Called, String> {
        let (host, line) = (self.host(), &self.terms);
        let (user, at) = user_and_host(target(message))?;
        if at != self.host_and_port() {
            return Err(format!("a call at {at}"));
        }
        let to = format!("sip:{user}@{host}");
        expect("To", address(message.need("To")), &to)?;
        let contact = format!("sip:rusterisk@{}", self.engine);
        expect("Contact", address(message.need("Contact")), &contact)?;

        let number = read(line.sends, user).ok_or(format!("the number {user} is not like that"))?;
        let is_for_help = ["000", "106"].contains(&&*number);
        let is_nobodys = NOBODYS.iter().any(|it| number.starts_with(it));
        if !is_for_help && !is_nobodys {
            return Err(format!("no test may dial {number}"));
        }

        let from = message.need("From");
        let is_hidden = message.get("Privacy") == Some("id");
        let elsewhere = ["P-Asserted-Identity", "Remote-Party-ID"].map(|name| message.get(name));
        let shown = if is_hidden {
            let hidden = "sip:anonymous@anonymous.invalid";
            expect("From", address(from), hidden)?;
            None
        } else {
            let (from_user, from_host) = user_and_host(address(from))?;
            let signs_in = line.sign_in.is_some();
            let own_host = match signs_in {
                true => host,
                false => self.engine.ip().to_string(),
            };
            expect("the host in From", from_host, &own_host)?;
            for it in elsewhere.into_iter().flatten() {
                let (_, at) = user_and_host(address(it))?;
                expect("the host beside the number", at, &own_host)?;
            }
            let sees = match (line.shown_in, elsewhere) {
                (ShownIn::From, [None, None]) => from_user,
                (ShownIn::Nowhere, [None, None]) => "",
                (ShownIn::AssertedIdentity, [Some(it), None])
                | (ShownIn::RemotePartyId, [None, Some(it)]) => user_and_host(address(it))?.0,
                _ => return Err(format!("the number stands in {elsewhere:?}")),
            };
            // Who it is stands in `From` as well, if the number does not.
            let own_name = line.from_user.as_deref();
            let own_name = own_name.or(line.sign_in.as_ref().map(|it| &*it.user));
            let name = own_name.filter(|_| line.shown_in != ShownIn::From);
            expect("the name in From", from_user, name.unwrap_or(from_user))?;
            let main_number = write(line.sends, line.main_number.as_str());
            let sees = if sees.is_empty() { &main_number } else { sees };
            let shown = read(line.sends, sees).ok_or(format!("the number {sees} in From"))?;
            if !self.numbers.contains(&shown) {
                return Err(format!("{shown} is no number of this line"));
            }
            // Emergency services look up the address of this one.
            if is_for_help && shown != line.main_number.as_str() {
                return Err(format!("{shown} calls for help"));
            }
            Some(shown)
        };
        if is_for_help && shown.is_none() {
            return Err("a call for help that hides its number".into());
        }
        let name = from.split_once("\" <").map(|(name, _)| name);
        Ok(Called {
            number,
            shown,
            name: name
                .and_then(|name| name.strip_prefix('"'))
                .map(str::to_owned),
            is_signed: false,
        })
    }

    // --- Signatures ---

    /// Passes on what is signed, and asks for a signature if it is not.
    fn is_let_through(&mut self, now: Duration, message: &Message) -> Result<Fate, String> {
        let code = self.moods.asks_with;
        let name = match code {
            401 => "Authorization",
            _ => "Proxy-Authorization",
        };
        let signature = self.signature(message, name)?;
        if matches!(signature, Signature::Good) {
            return Ok(Fate::PassOn);
        }
        if message.method() == "INVITE" && self.moods.tries_first {
            let trying = message.reply(100, "Trying");
            self.post(trying.write());
        }
        self.challenge(now, message, code, &signature);
        Ok(Fate::Done)
    }

    fn challenge(&mut self, now: Duration, message: &Message, code: u16, signature: &Signature) {
        let name = match code {
            401 => "WWW-Authenticate",
            _ => "Proxy-Authenticate",
        };
        let (realm, stale) = match signature {
            Signature::Good => return,
            Signature::Missing(realm) => (*realm, ""),
            Signature::Stale(realm) => (*realm, ", stale=true"),
        };
        let keeps = self.moods.nonces == Nonces::Kept;
        let mut kept = self.nonces.iter().filter(|_| keeps);
        let nonce = match kept.find(|it| it.realm == realm && !it.is_over) {
            Some(kept) => kept.text.clone(),
            None => {
                let text = word(&mut self.random);
                self.nonces.push(Nonce {
                    text: text.clone(),
                    realm,
                    count: 0,
                    is_over: false,
                });
                text
            }
        };
        let value = format!(
            "Digest realm=\"{realm}\", nonce=\"{nonce}\", algorithm=MD5, qop=\"auth\"{stale}"
        );
        self.reply(now, message, code, vec![(name.to_owned(), value)]);
    }

    /// Whether the request has the right signature for each realm. A wrong one is an error, because
    /// the engine has the password.
    fn signature(&mut self, message: &Message, header: &str) -> Result<Signature, String> {
        let Some(sign_in) = &self.terms.sign_in else {
            return Err("there is no password for this line, and this asks for one".into());
        };
        let (user, password) = (sign_in.user.to_string(), password(sign_in));
        let given: Vec<String> = message.all(header).map(str::to_owned).collect();
        for realm in self.moods.realms.clone() {
            let of_realm = |it: &&String| in_challenge(it, "realm").as_deref() == Some(realm);
            let Some(value) = given.iter().find(of_realm) else {
                return Ok(Signature::Missing(realm));
            };
            let part = |name: &str| in_challenge(value, name).ok_or(format!("no {name}: {value}"));
            let uri = part("uri")?;
            expect("the address that is signed", &uri, target(message))?;
            expect("the name of the line", &part("username")?, &user)?;
            let (nonce, once, count) = (part("nonce")?, part("cnonce")?, part("nc")?);
            expect("qop", &part("qop")?, "auth")?;
            let secret = hash(&format!("{user}:{realm}:{password}"));
            let asked = hash(&format!("{}:{uri}", message.method()));
            let right = hash(&format!("{secret}:{nonce}:{count}:{once}:auth:{asked}"));
            expect("the signature", &part("response")?, &right)?;
            let number = u32::from_str_radix(&count, 16).map_err(|_| format!("nc={count}"))?;
            let mut nonces = self.nonces.iter_mut();
            let known = nonces.find(|it| it.text == nonce && it.realm == realm);
            let known = known.ok_or(format!("nobody has given out the nonce {nonce}"))?;
            let is_counted = known.count < number;
            // Only one that was given out more than once can be signed by two calls at once.
            if !is_counted && self.moods.nonces != Nonces::Kept {
                return Err(format!("nc={count} after {}", known.count));
            }
            known.count = known.count.max(number);
            let was_over = known.is_over;
            known.is_over |= !is_counted || self.moods.nonces != Nonces::Kept;
            match self.moods.nonces {
                Nonces::Refused => return Ok(Signature::Missing(realm)),
                Nonces::Kept | Nonces::Once if is_counted && !was_over => {}
                _ => return Ok(Signature::Stale(realm)),
            }
        }
        Ok(Signature::Good)
    }

    // --- Small things ---

    /// Who the line is for its provider: the name in `From` for one that signs in.
    fn name(&self) -> String {
        let line = &self.terms;
        let user = line.sign_in.as_ref().map(|it| &it.user);
        let name = line.from_user.as_ref().or(user);
        name.map_or_else(
            || write(line.sends, line.main_number.as_str()),
            |name| name.to_string(),
        )
    }

    /// The provider's domain, by the contract.
    fn host(&self) -> String {
        let line = &self.terms;
        line.domain.as_deref().unwrap_or(&line.server).to_owned()
    }

    /// The same in the first line of a request. Without a domain it says where the server is.
    fn host_and_port(&self) -> String {
        let line = &self.terms;
        let port = line
            .port
            .filter(|port| line.domain.is_none() && *port != 5060);
        let port = port.map_or(String::new(), |port| format!(":{port}"));
        format!("{}{port}", self.host())
    }

    /// A final reply. That to an `INVITE` comes again until the `ACK` is here.
    fn reply(&mut self, now: Duration, message: &Message, code: u16, more: Vec<(String, String)>) {
        let mut reply = message.reply(code, reason(code));
        let mark = word(&mut self.random);
        if tag(message.need("To")).is_none() {
            set(
                &mut reply,
                "To",
                format!("{};tag={mark}", message.need("To")),
            );
        }
        // It says where the request came from (RFC 3581, 4).
        if parameter(message.need("Via"), "rport").is_none() {
            let (host, port) = (self.engine.ip(), self.engine.port());
            let via = message.need("Via").replacen(";rport", "", 1);
            set(
                &mut reply,
                "Via",
                format!("{via};received={host};rport={port}"),
            );
        }
        reply.headers.extend(more);
        let reply = reply.write();
        self.post(reply.clone());
        let is_invite = message.method() == "INVITE";
        self.got.push(Got {
            branch: message.branch().unwrap_or_default().to_owned(),
            method: message.method().to_owned(),
            reply,
            next: is_invite.then_some(now + T1),
            wait: T1,
            until: now + GIVE_UP + T2,
        });
    }

    fn post(&mut self, bytes: Vec<u8>) {
        self.out.push((self.address.port(), self.engine, bytes));
    }

    fn complain(&mut self, now: Duration, why: &str, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_end().replace("\r\n", "\n    ");
        let what = format!("{}: {why}", self.people.user);
        if !self.complaints.iter().any(|old| old.contains(&what)) {
            self.complaints
                .push(format!("{now:.3?} {what}\n    {text}"));
        }
    }
}

fn password(sign_in: &link::TrunkSignIn) -> String {
    match &sign_in.password {
        link::TrunkPassword::This(password) => password.expose().to_owned(),
        // Nobody knows it here either, so no signature can be right.
        link::TrunkPassword::Kept => String::new(),
    }
}

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        407 => "Proxy Authentication Required",
        423 => "Interval Too Brief",
        503 => "Service Unavailable",
        _ => "No",
    }
}

fn target(message: &Message) -> &str {
    match &message.start {
        Start::Request { uri, .. } => uri,
        Start::Reply { .. } => "",
    }
}

fn expect(what: &str, is: &str, wanted: &str) -> Result<(), String> {
    match is == wanted {
        true => Ok(()),
        false => Err(format!("{what} is {is:?} and not {wanted:?}")),
    }
}

/// Both parts of `sip:0491570156@phones.example`.
fn user_and_host(uri: &str) -> Result<(&str, &str), String> {
    let parts = uri.strip_prefix("sip:").and_then(|it| it.split_once('@'));
    parts.ok_or(format!("{uri:?} has no number"))
}

/// Reads a number that is written like that: `+61491570156`, or `000`. `None`: it is not.
fn read(format: NumberFormat, number: &str) -> Option<String> {
    if ["000", "106"].contains(&number) {
        return Some(number.to_owned());
    }
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|it| it.is_ascii_digit());
    let is_short = |text: &str| {
        text.len() == 6 && text.starts_with("13")
            || text.len() == 10 && (text.starts_with("1300") || text.starts_with("1800"))
    };
    let full = match format {
        NumberFormat::InternationalWithPlus => number.strip_prefix('+')?.to_owned(),
        NumberFormat::International => number.to_owned(),
        NumberFormat::National | NumberFormat::NationalWithoutZero => {
            if let Some(overseas) = number.strip_prefix("0011") {
                overseas.to_owned()
            } else if is_short(number) {
                format!("61{number}")
            } else {
                let without = match format {
                    NumberFormat::National => number.strip_prefix('0')?,
                    _ => number,
                };
                if without.len() != 9 || without.starts_with('0') {
                    return None;
                }
                format!("61{without}")
            }
        }
    };
    digits(&full).then(|| format!("+{full}"))
}

/// The other way round.
fn write(format: NumberFormat, number: &str) -> String {
    let digits = number.trim_start_matches('+');
    let national = digits.strip_prefix("61");
    match (format, national) {
        (NumberFormat::InternationalWithPlus, _) => format!("+{digits}"),
        (NumberFormat::International, _) => digits.to_owned(),
        (_, None) => format!("0011{digits}"),
        (_, Some(national)) if national.starts_with('1') => national.to_owned(),
        (NumberFormat::NationalWithoutZero, Some(national)) => national.to_owned(),
        (NumberFormat::National, Some(national)) => format!("0{national}"),
    }
}

#[cfg(test)]
mod tests;
