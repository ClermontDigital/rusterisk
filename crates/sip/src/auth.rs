//! Signing in with a password, as in RFC 7616 and RFC 2617, with MD5 because phones know nothing
//! else.
//!
//! A challenge carries its own proof that it is ours, so nothing is kept of someone who asks for
//! one. Whoever answers it with a wrong password is remembered for a while.

use std::{
    collections::{BTreeMap, VecDeque},
    net::IpAddr,
    time::Duration,
};

use hmac::{Hmac, KeyInit, Mac};
use link::Site;
use md5::{Digest, Md5};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use tracing::info;
use types::{DeviceId, DeviceKind, DigestSum, REALM, Random, SipDigest, limits};

use crate::{
    answers::{Answer, Used},
    complaints::{Complaints, short},
    message::{Echo, Name, Request, Uri, split},
    pace::Pace,
};

/// How long the ID of a device is. It is the username of a phone.
const USERNAME: usize = 17;

/// The number of a site that breaks while it is put to use.
#[cfg(test)]
pub const FAULTY_SITE: u64 = u64::MAX;

/// Looking for this username breaks.
#[cfg(test)]
pub const FAULTY_NAME: &str = "faulty-name";

pub struct Auth {
    key: [u8; 64],
    /// How many challenges there have been. Tells which of two is older.
    made: u64,
    /// Every one of the site, also those that have no password.
    devices: BTreeMap<DeviceId, Device>,
    /// Those that are not in the site any more and still have a call for help, or the last messages
    /// of another call.
    removed: BTreeMap<DeviceId, Asks>,
    /// What the site says about it.
    nobody_can_sign_in: bool,
    /// Stands in for a device that does not exist or has no password, so that all take the same way.
    nobody: String,
    brake: Brake,
    /// For names and passwords together. Whether a line is written now, which takes time, must not
    /// depend on whether there is such a name.
    wrong_names: Complaints,
    unusable: Complaints,
    for_others: Complaints,
    elsewhere: Complaints,
}

#[derive(Debug)]
struct Device {
    kind: DeviceKind,
    /// `None` for a browser. Nothing can be signed in its name, whatever it is signed with.
    digest: Option<SipDigest>,
    used: Used,
    asks: Asks,
}

#[derive(Debug, Clone, Default)]
struct Asks {
    ordinary: Pace,
    in_calls_for_help: Pace,
}

/// What a device can ask for. Each has a count of its own, so that nothing else can use up the room
/// of a call for help. How often it can begin one, `dials` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wish {
    Ordinary,
    InCallForHelp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotSignedIn {
    /// It has not answered any challenge.
    Unproven,
    /// It answers a challenge that is too old, or that this address never got. The phone tries again
    /// without asking anybody. Whether its password is right, it does not hear.
    Stale,
    /// After too many wrong passwords. This one was not even looked at, and it gets no reply.
    TooOften,
    /// It has answered a good challenge, and not as one of the phones would.
    Wrong(Answer),
    /// It has answered a good challenge, and there is no list to look for its name.
    NoList(Answer),
}

impl Auth {
    pub fn new(site: &Site, random: &mut dyn Random) -> Self {
        let mut key = [0; 64];
        random.fill(&mut key);
        let mut nobody = [0; 16];
        random.fill(&mut nobody);
        let mut auth = Self {
            key,
            made: 0,
            devices: BTreeMap::new(),
            removed: BTreeMap::new(),
            nobody_can_sign_in: true,
            nobody: hex(&nobody),
            brake: Brake::default(),
            wrong_names: Complaints::default(),
            unusable: Complaints::default(),
            for_others: Complaints::default(),
            elsewhere: Complaints::default(),
        };
        auth.set_site(site);
        auth
    }

    /// Gives the devices that cannot go on: those that are gone, have a new password, or are of
    /// another kind now.
    ///
    /// Nothing changes before the new table is ready. If something broke on the way, no phone could
    /// sign in any more.
    pub fn set_site(&mut self, site: &Site) -> Vec<DeviceId> {
        let mut devices = BTreeMap::new();
        for device in site.extensions.iter().flat_map(|e| &e.devices) {
            let known = self.devices.get(&device.id);
            let asks = known.map(|known| &known.asks);
            let asks = asks.or_else(|| self.removed.get(&device.id));
            let same = known.filter(|known| known.digest == device.digest);
            let device_now = Device {
                kind: device.kind,
                digest: device.digest.clone(),
                used: same.map(|same| same.used.clone()).unwrap_or_default(),
                asks: asks.cloned().unwrap_or_default(),
            };
            devices.insert(device.id.clone(), device_now);
        }
        #[cfg(test)]
        assert!(site.revision != FAULTY_SITE, "a site that breaks");
        self.nobody_can_sign_in = site.nobody_can_sign_in();
        let mut old = std::mem::replace(&mut self.devices, devices);
        old.retain(|id, before| {
            let now = self.devices.get(id);
            now.is_none_or(|now| now.kind != before.kind || now.digest != before.digest)
        });
        self.removed.retain(|id, _| !self.devices.contains_key(id));
        for (id, before) in &old {
            if !self.devices.contains_key(id) {
                self.removed.insert(id.clone(), before.asks.clone());
            }
        }
        old.into_keys().collect()
    }

    /// Forgets those that were removed, except the ones that still have a leg.
    pub fn forget_removed(&mut self, has_leg: impl Fn(&DeviceId) -> bool) {
        self.removed.retain(|id, _| has_leg(id));
    }

    /// See `Site::nobody_can_sign_in`.
    pub fn nobody_can_sign_in(&self) -> bool {
        self.nobody_can_sign_in
    }

    /// Whether this device is in the site and signs in with a password.
    pub fn is_phone(&self, device: &DeviceId) -> bool {
        let device = self.devices.get(device);
        device.is_some_and(|device| device.digest.is_some())
    }

    /// Which digest a device of the site signs in with. `None`: it cannot sign in.
    pub fn signs_in_with(&self, device: &DeviceId) -> Option<DigestSum> {
        let device = self.devices.get(device)?;
        device.digest.as_ref().map(DigestSum::of)
    }

    /// What a desk phone of the site signs in with.
    pub fn desk_phone(&self, device: &DeviceId) -> Option<&SipDigest> {
        let device = self.devices.get(device);
        let device = device.filter(|device| device.kind == DeviceKind::Desk);
        device.and_then(|device| device.digest.as_ref())
    }

    /// Of a device of the site.
    pub fn kind(&self, device: &DeviceId) -> Option<DeviceKind> {
        self.devices.get(device).map(|device| device.kind)
    }

    /// Whether this is an app or a browser of the site.
    pub fn is_app(&self, device: &DeviceId) -> bool {
        let device = self.devices.get(device);
        device.is_some_and(|device| device.kind != DeviceKind::Desk)
    }

    /// The value of `WWW-Authenticate`.
    pub fn challenge(&mut self, now: Duration, address: IpAddr, is_stale: bool) -> String {
        self.made = self.made.saturating_add(1);
        let nonce = self.nonce(whole_seconds(now), self.made, address);
        let stale = if is_stale { ", stale=true" } else { "" };
        format!("Digest realm=\"{REALM}\", nonce=\"{nonce}\", algorithm=MD5, qop=\"auth\"{stale}")
    }

    /// The device that signed this request. Nothing holds up an emergency call.
    ///
    /// A phone shows only that it cannot sign in, and what it hears back must not say more than
    /// that. So the log says why.
    ///
    /// `on_a_connection`: the front has seen the key of an app there. Without that, the password
    /// of an app is worth what a wrong one is, because whoever can read the database has it.
    pub fn check(
        &mut self,
        now: Duration,
        address: IpAddr,
        request: &Request,
        (on_a_connection, is_emergency): (bool, bool),
    ) -> Result<DeviceId, NotSignedIn> {
        use NotSignedIn::{NoList, Stale, TooOften, Unproven, Wrong};
        let signed = match signature(request) {
            Ok(signed) => signed.ok_or(Unproven)?,
            Err(why) => {
                if let Some(unsaid) = self.unusable.add(now) {
                    info!(unsaid, %address, "a phone cannot sign in: its Authorization {why}");
                }
                let answer = self.answer(now, address, request)?;
                return Err(match self.nobody_can_sign_in() {
                    true => NoList(answer),
                    false => Wrong(answer),
                });
            }
        };
        #[cfg(test)]
        assert!(signed.user != FAULTY_NAME, "a name that breaks");
        // This comes first. It proves that the sender is where the request says, so nothing is kept
        // of an address that somebody made up. And nobody finds out about a password past the brake
        // by answering a challenge that they made up.
        let challenge = self.serial(now, address, &signed.nonce).ok_or(Stale)?;
        let count = signed.count;
        let answer = Answer { challenge, count };
        // Every name and every password looks the same then, and none counts as a wrong one.
        if self.nobody_can_sign_in() {
            return Err(NoList(answer));
        }
        let Ok(id) = DeviceId::parse(&signed.user) else {
            self.wrong_name(now, address, &signed.user);
            return Err(Wrong(answer));
        };
        let pair = (id, address.to_canonical());
        if !is_emergency && self.brake.holds(now, &pair) {
            return Err(TooOften);
        }
        if !self.is_signed_by(&pair.0, &signed, request) {
            self.wrong_name(now, address, &signed.user);
            self.brake.failed(now, pair);
            return Err(Wrong(answer));
        }
        // Or someone could take the signature of one call for a call to another number.
        if !signed.is_for(request) {
            if let Some(unsaid) = self.for_others.add(now) {
                let (device, method) = (short(pair.0.as_str()), request.method.as_str());
                info!(
                    unsaid, %address, %device, method,
                    "a phone cannot sign in: the uri that it signed is not the one of its request"
                );
            }
            return Err(Wrong(answer));
        }
        let is_app = self.kind(&pair.0) == Some(DeviceKind::App);
        if is_app && !on_a_connection && !is_emergency {
            if let Some(unsaid) = self.elsewhere.add(now) {
                let device = short(pair.0.as_str());
                info!(
                    unsaid, %address, %device,
                    "a phone cannot sign in: it is an app, and comes without a connection of its own"
                );
            }
            // As a wrong one, or whoever tries passwords would see which one is never held up.
            self.brake.failed(now, pair);
            return Err(Wrong(answer));
        }
        let device = self.devices.get_mut(&pair.0).ok_or(Wrong(answer))?;
        if !device.used.take(answer) {
            return Err(Stale);
        }
        self.brake.passed(&pair);
        Ok(pair.0)
    }

    /// What answers a challenge of ours in a request whose signature cannot be used.
    fn answer(
        &self,
        now: Duration,
        address: IpAddr,
        request: &Request,
    ) -> Result<Answer, NotSignedIn> {
        let mut why = NotSignedIn::Unproven;
        for (nonce, count) in request.headers.all(Name::Authorization).filter_map(answer) {
            match self.serial(now, address, nonce) {
                Some(challenge) => return Ok(Answer { challenge, count }),
                None => why = NotSignedIn::Stale,
            }
        }
        Err(why)
    }

    /// Whether this device exists and its password was used. That takes as long for one that does
    /// not exist. One without a password is treated in the same way.
    fn is_signed_by(&self, id: &DeviceId, signed: &Signed, request: &Request) -> bool {
        let device = self.devices.get(id);
        let digest = device.and_then(|device| device.digest.as_ref());
        let known = digest.map_or(&*self.nobody, SipDigest::expose);
        let expected = signed.expected(known, request.method.as_str());
        let is_right = bool::from(expected.as_bytes().ct_eq(signed.response.as_bytes()));
        is_right && digest.is_some()
    }

    fn wrong_name(&mut self, now: Duration, address: IpAddr, user: &str) {
        if let Some(unsaid) = self.wrong_names.add(now) {
            let id = DeviceId::parse(user).ok();
            let why = match id.is_some_and(|id| self.is_phone(&id)) {
                true => "its password is wrong",
                false => "no phone has this username",
            };
            let username = shown(user);
            info!(unsaid, %address, %username, "a phone cannot sign in: {why}");
        }
    }

    /// Whether this device may begin something now, or has to wait because it has begun too much.
    pub fn may_ask(&mut self, now: Duration, device: &DeviceId, wish: Wish) -> bool {
        let known = self.devices.get_mut(device).map(|device| &mut device.asks);
        let Some(asks) = known.or_else(|| self.removed.get_mut(device)) else {
            return false;
        };
        let asked = match wish {
            Wish::Ordinary => &mut asks.ordinary,
            Wish::InCallForHelp => &mut asks.in_calls_for_help,
        };
        asked.take(now, limits::REQUESTS_PER_SECOND)
    }

    fn nonce(&self, made_at: u32, serial: u64, address: IpAddr) -> String {
        let proof: [u8; 16] = self.proof(b"challenge", |mac| {
            mac.update(&made_at.to_be_bytes());
            mac.update(&serial.to_be_bytes());
            mac.update(address.to_canonical().to_string().as_bytes());
        });
        format!("{made_at:x}.{serial:x}.{}", hex(&proof))
    }

    /// The number of a challenge. `None` if we have not made it for this address, or if it is too
    /// old.
    fn serial(&self, now: Duration, address: IpAddr, nonce: &str) -> Option<u64> {
        let mut parts = nonce.split('.');
        let made_at = u32::from_str_radix(parts.next()?, 16).ok()?;
        let serial = u64::from_str_radix(parts.next()?, 16).ok()?;
        let expected = self.nonce(made_at, serial, address);
        let is_ours = bool::from(expected.as_bytes().ct_eq(nonce.as_bytes()));
        let age = whole_seconds(now).saturating_sub(made_at);
        let is_fresh = Duration::from_secs(age.into()) < limits::CHALLENGE_TIME;
        (is_ours && is_fresh).then_some(serial)
    }

    /// Our tag in a reply of which nothing is kept. When the request comes again, it is the same.
    pub fn tag(&self, echo: &Echo) -> String {
        let proof: [u8; 8] = self.proof(b"tag", |mac| mac.update(echo.head().as_bytes()));
        hex(&proof)
    }

    /// The beginning of an HMAC. Short, because a reply to a stranger should not be much longer than
    /// what they sent.
    fn proof<const N: usize>(
        &self,
        what_for: &[u8],
        add: impl FnOnce(&mut Hmac<Sha256>),
    ) -> [u8; N] {
        let mut mac = Hmac::<Sha256>::new(&self.key.into());
        mac.update(what_for);
        add(&mut mac);
        let whole: [u8; 32] = mac.finalize().into_bytes().into();
        let mut beginning = [0; N];
        for (to, from) in beginning.iter_mut().zip(whole) {
            *to = from;
        }
        beginning
    }
}

/// What the log may say of a username. Some people put the password into the wrong field. So of
/// what does not look like the ID of a device, it also says how long it is.
fn shown(user: &str) -> String {
    let start = short(user);
    if DeviceId::parse(user).is_ok() {
        return start;
    }
    let length = user.chars().count();
    format!("{start} ({length} characters, an ID has {USERNAME})")
}

fn whole_seconds(now: Duration) -> u32 {
    u32::try_from(now.as_secs()).unwrap_or(u32::MAX)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A device, and an address that has answered a challenge in its name.
type Pair = (DeviceId, IpAddr);

/// Slows down whoever tries one password after the other. Also for devices that do not exist, or
/// this would tell them apart.
///
/// It keeps only so many pairs, and the one that has been quiet for the longest time makes room. So
/// it cannot hold up someone who uses very many names, and it does not have to: a password has 32
/// random characters, and nobody finds that by trying. What the brake saves is work and noise.
#[derive(Debug, Default)]
struct Brake {
    /// The times of the last failures of each pair, oldest first.
    failures: BTreeMap<Pair, VecDeque<Duration>>,
}

impl Brake {
    const MOST: usize = limits::DEVICES;

    /// Whether this pair has to wait before it is looked at again.
    fn holds(&self, now: Duration, pair: &Pair) -> bool {
        let Some(failures) = self.failures.get(pair) else {
            return false;
        };
        let is_within = |time: Option<&Duration>, limit| {
            time.is_some_and(|time| now < time.saturating_add(limit))
        };
        failures.len() >= limits::FAILURES
            && is_within(failures.front(), limits::FAILURES_WITHIN)
            && is_within(failures.back(), limits::FAILED_WAIT)
    }

    fn failed(&mut self, now: Duration, pair: Pair) {
        if self.failures.len() >= Self::MOST && !self.failures.contains_key(&pair) {
            // The one that has been quiet for the longest time makes room.
            let pairs = self.failures.iter();
            let quiet = pairs.min_by_key(|(_, times)| times.back().copied());
            if let Some(pair) = quiet.map(|(pair, _)| pair.clone()) {
                self.failures.remove(&pair);
            }
        }
        let times = self.failures.entry(pair).or_default();
        times.push_back(now);
        if times.len() > limits::FAILURES {
            times.pop_front();
        }
    }

    fn passed(&mut self, pair: &Pair) {
        self.failures.remove(pair);
    }
}

/// The value of `Authorization`.
struct Signed {
    user: String,
    nonce: String,
    uri: String,
    response: String,
    cnonce: String,
    qop: String,
    /// As it was sent, because it is part of the digest.
    count_text: String,
    count: u32,
}

/// `None` if the request has no signature. The error says what is wrong with the first one.
fn signature(request: &Request) -> Result<Option<Signed>, &'static str> {
    let mut wrong = Ok(None);
    for value in request.headers.all(Name::Authorization) {
        match Signed::read(value) {
            Ok(signed) => return Ok(Some(signed)),
            Err(why) => wrong = wrong.and(Err(why)),
        }
    }
    wrong
}

/// The challenge that a value of `Authorization` names, and the counter, whatever is wrong with the
/// rest. A phone that does not count has 0.
fn answer(value: &str) -> Option<(&str, u32)> {
    let part = |name: &str| {
        let parts = value.split(',').filter_map(|part| part.split_once('='));
        // In front of the first name is the word `Digest`.
        let mut parts = parts.filter_map(|(names, value)| {
            let known = names.split_whitespace().next_back()?;
            Some((known, value.trim().trim_matches('"')))
        });
        let found = parts.find(|(known, _)| known.eq_ignore_ascii_case(name));
        found.map(|(_, value)| value)
    };
    let count = part("nc").and_then(|count| u32::from_str_radix(count, 16).ok());
    Some((part("nonce")?, count.unwrap_or_default()))
}

impl Signed {
    /// The error says why it is not for us, or not what we asked for.
    fn read(value: &str) -> Result<Self, &'static str> {
        const UNREADABLE: &str = "cannot be read";
        const INCOMPLETE: &str = "does not have all parts";
        let (scheme, rest) = value.split_once([' ', '\t']).ok_or(UNREADABLE)?;
        if !scheme.eq_ignore_ascii_case("Digest") {
            return Err("is not of the kind Digest");
        }
        let parts = split(rest, ',').ok_or(UNREADABLE)?;
        let params: Option<Vec<(&str, String)>> = parts
            .iter()
            .map(|part| {
                let (name, value) = part.split_once('=')?;
                Some((name.trim_end(), unquoted(value.trim_start())?))
            })
            .collect();
        let params = params.ok_or(UNREADABLE)?;
        let get = |name: &str| {
            let mut params = params.iter();
            let found = params.find(|(known, _)| known.eq_ignore_ascii_case(name));
            found.map(|(_, value)| value.clone())
        };
        if get("realm").is_none_or(|realm| realm != REALM) {
            return Err("is for another realm");
        }
        if get("algorithm").is_some_and(|name| !name.eq_ignore_ascii_case("MD5")) {
            return Err("has another algorithm than MD5");
        }
        let qop = get("qop").filter(|qop| qop.eq_ignore_ascii_case("auth"));
        let qop = qop.ok_or("has no qop=auth")?;
        let need = |name| get(name).ok_or(INCOMPLETE);
        let count_text = need("nc")?;
        let is_count = count_text.len() == 8 && count_text.bytes().all(|b| b.is_ascii_hexdigit());
        let count = u32::from_str_radix(&count_text, 16).ok();
        Ok(Self {
            user: need("username")?,
            nonce: need("nonce")?,
            uri: need("uri")?,
            response: need("response")?.to_ascii_lowercase(),
            cnonce: need("cnonce")?,
            qop,
            count: count.filter(|_| is_count).ok_or(UNREADABLE)?,
            count_text,
        })
    }

    fn expected(&self, digest: &str, method: &str) -> String {
        let md5 = |text: String| hex(&Md5::digest(text));
        let Self {
            nonce,
            uri,
            cnonce,
            qop,
            count_text,
            ..
        } = self;
        let what = md5(format!("{method}:{uri}"));
        md5(format!(
            "{digest}:{nonce}:{count_text}:{cnonce}:{qop}:{what}"
        ))
    }

    /// Whether the address that was signed is the one of the request. All addresses of emergency
    /// services are the same one, in whatever form a phone writes them.
    fn is_for(&self, request: &Request) -> bool {
        let is_for = |uri: Uri| {
            let are_for_help = uri.is_for_help() && request.uri.is_for_help();
            are_for_help || uri.is_same_place(&request.uri)
        };
        Uri::read(&self.uri).is_some_and(is_for)
    }
}

/// `None` if the quotes do not end.
fn unquoted(value: &str) -> Option<String> {
    let Some(rest) = value.strip_prefix('"') else {
        return Some(value.to_owned());
    };
    let mut text = String::new();
    let mut rest = rest.chars();
    loop {
        match rest.next()? {
            '"' => return rest.next().is_none().then_some(text),
            '\\' => text.push(rest.next()?),
            c => text.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_of_the_rfc() {
        // RFC 2617, section 3.5.
        let signed = Signed {
            user: "Mufasa".into(),
            nonce: "dcd98b7102dd2f0e8b11d0f600bfb0c093".into(),
            uri: "/dir/index.html".into(),
            response: String::new(),
            cnonce: "0a4f113b".into(),
            qop: "auth".into(),
            count_text: "00000001".into(),
            count: 1,
        };
        let digest = hex(&Md5::digest("Mufasa:testrealm@host.com:Circle Of Life"));
        let expected = signed.expected(&digest, "GET");
        assert_eq!(expected, "6629fae49393a05397450978507c4ef1");
    }

    #[test]
    fn an_answer_that_cannot_be_used_still_names_its_challenge() {
        for (value, expected) in [
            ("Digest nonce=\"a.b\"", Some(("a.b", 0))),
            (
                "Digest username=\"\", NONCE = a.b , nc = \"0000001f\"",
                Some(("a.b", 31)),
            ),
            ("nonce=a.b,nc=x", Some(("a.b", 0))),
            (
                "Digest username=\"a,b\"c\", cnonce=c, nonce=\"a.b\", nc=2",
                Some(("a.b", 2)),
            ),
            ("Digest realm=\"rusterisk\", cnonce=\"a.b\"", None),
            ("Digest", None),
            ("", None),
        ] {
            assert_eq!(answer(value), expected, "{value}");
        }
    }

    #[test]
    fn the_brake_forgets_who_has_been_quiet_for_the_longest_time() {
        let pair = |n: u32| {
            let id = DeviceId::parse("d00000000000000a1").unwrap();
            (id, IpAddr::from(n.to_be_bytes()))
        };
        let second = Duration::from_secs(1);
        let mut brake = Brake::default();
        let most = u32::try_from(Brake::MOST).unwrap();
        for n in 0..most {
            brake.failed(n * second, pair(n));
        }
        // Someone who goes on failing stays.
        brake.failed(most * second, pair(0));
        assert_eq!(brake.failures.len(), Brake::MOST);
        brake.failed(most * second, pair(most));
        assert_eq!(brake.failures.len(), Brake::MOST);
        for (n, is_there) in [(0, true), (1, false), (2, true), (most, true)] {
            assert_eq!(brake.failures.contains_key(&pair(n)), is_there, "{n}");
        }
        for _ in 0..100 {
            brake.failed(most * second, pair(0));
        }
        assert_eq!(brake.failures[&pair(0)].len(), limits::FAILURES);
    }

    #[test]
    fn quotes() {
        assert_eq!(unquoted("auth").as_deref(), Some("auth"));
        assert_eq!(unquoted("\"a \\\"b\\\\\"").as_deref(), Some("a \"b\\"));
        assert_eq!(unquoted("\"\"").as_deref(), Some(""));
        for bad in ["\"", "\"a", "\"a\\", "\"a\"b", "\"a\\\""] {
            assert_eq!(unquoted(bad), None, "{bad}");
        }
    }
}
