//! What only a provider says: what it wants to have signed, for how long a line is signed in, and
//! who calls. A header that makes no sense counts as missing, and the message itself still counts.

use std::net::IpAddr;

use types::limits;

use crate::message::{Address, Headers, Name, Request, Uri, Via, seconds, split};

/// One way to sign that a 401 or a 407 offers, as in RFC 7616.
///
/// The parts are as they stand between their quotes. They go back like that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Challenge<'a> {
    pub realm: &'a str,
    pub nonce: &'a str,
    pub opaque: Option<&'a str>,
    /// `None` means MD5.
    pub algorithm: Option<&'a str>,
    /// `None`: it wants the short form of RFC 2069.
    pub qop: Option<&'a str>,
    /// What was signed before was right, only with a nonce that is too old now.
    pub is_stale: bool,
}

/// The one that the provider likes best comes first (RFC 8760, 2.3). There is one in each line,
/// because commas stand in them as well.
pub fn challenges(headers: &Headers, name: Name) -> impl Iterator<Item = Challenge<'_>> {
    headers.all(name).filter_map(Challenge::read)
}

impl<'a> Challenge<'a> {
    fn read(line: &'a str) -> Option<Self> {
        let (scheme, rest) = line.split_once([' ', '\t'])?;
        if !scheme.eq_ignore_ascii_case("Digest") {
            return None;
        }
        let mut params: Vec<(&str, &str)> = Vec::new();
        for part in split(rest, ',')? {
            let (name, value) = part.split_once('=')?;
            let name = name.trim_end();
            let value = without_quotes(value.trim_start())?;
            // A second challenge in the same line would mix with the first.
            let is_new = !params
                .iter()
                .any(|(known, _)| known.eq_ignore_ascii_case(name));
            // What we send back must not be able to end the line that it stands in.
            let is_clean = !value.contains(|c: char| c.is_ascii_control());
            if !is_new || !is_clean || name.contains([' ', '\t']) {
                return None;
            }
            params.push((name, value));
        }
        let get = |name: &str| {
            let mut params = params.iter();
            let found = params.find(|(known, _)| known.eq_ignore_ascii_case(name));
            found.map(|(_, value)| *value)
        };
        let (realm, nonce, opaque) = (get("realm")?, get("nonce")?, get("opaque"));
        // All of it comes back in our next request.
        let length = [realm, nonce, opaque.unwrap_or_default()].map(str::len);
        if length.iter().sum::<usize>() > limits::OWN_REQUEST_BYTES {
            return None;
        }
        Some(Self {
            realm,
            nonce,
            opaque,
            algorithm: get("algorithm"),
            qop: get("qop"),
            is_stale: get("stale").is_some_and(|stale| stale.eq_ignore_ascii_case("true")),
        })
    }
}

/// `None` if the quotes do not begin and end the value.
fn without_quotes(value: &str) -> Option<&str> {
    let text = match value.strip_prefix('"') {
        Some(rest) => rest.strip_suffix('"')?,
        None => value,
    };
    let mut is_escaped = false;
    for c in text.chars() {
        is_escaped = match c {
            '"' if !is_escaped => return None,
            '\\' => !is_escaped,
            _ => false,
        };
    }
    (!is_escaped).then_some(text)
}

/// What the 200 to a `REGISTER` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedIn {
    /// For how long. `None` if it does not say so.
    pub seconds: Option<u32>,
    /// Where somebody is signed in as well. That can be a line of ours from before.
    pub others: Vec<Uri>,
}

/// `contact` is the address that we have given.
pub fn signed_in(headers: &Headers, contact: &Uri) -> SignedIn {
    let contacts = headers.list(Name::Contact).unwrap_or_default();
    let contacts = contacts.into_iter().filter_map(|value| {
        let address = Address::read(value)?;
        Some((Uri::read(address.uri)?, address))
    });
    let contacts: Vec<(Uri, Address<'_>)> = contacts.collect();
    let same = contacts
        .iter()
        .position(|(uri, _)| uri.is_same_place(contact));
    // Some providers write the address that they see in place of the one that we have given.
    let ours = same.or((contacts.len() == 1).then_some(0));
    let own = ours.and_then(|ours| {
        let (_, address) = contacts.get(ours)?;
        seconds(address.param("expires")?.trim_matches('"'))
    });
    let others = contacts.into_iter().enumerate();
    let others = others.filter(|(n, _)| Some(*n) != ours);
    SignedIn {
        seconds: own.or_else(|| headers.expires()),
        others: others.map(|(_, (uri, _))| uri).collect(),
    }
}

/// How long a sign-in has to be at least, in the 423 to a shorter one.
pub fn min_expires(headers: &Headers) -> Option<u32> {
    seconds(headers.all(Name::MinExpires).next()?)
}

/// In how many seconds we may ask again. A remark or a parameter can stand behind the number.
pub fn retry_after(headers: &Headers) -> Option<u32> {
    let value = headers.all(Name::RetryAfter).next()?;
    seconds(value.split([';', '(']).next()?.trim_end())
}

/// Where our request came from, as its reply says. A router in front of us can change both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SeenAt {
    pub address: Option<IpAddr>,
    pub port: Option<u16>,
}

/// RFC 3261, 18.2.1, and RFC 3581.
pub fn seen_at(headers: &Headers) -> SeenAt {
    let Some(via) = headers.all(Name::Via).next().and_then(Via::read) else {
        return SeenAt::default();
    };
    // Without a value, it is as we have written it, so nobody has looked.
    let port = via.param("rport").and_then(|port| port.parse().ok());
    let address = match via.param("received") {
        Some(address) => address.trim_matches(['[', ']']).parse().ok(),
        // With only the port, it is the address that we have named.
        None => port.and(via.address),
    };
    SeenAt { address, port }
}

/// Who calls, the most reliable first: `P-Asserted-Identity`, `Remote-Party-ID`, `From`. Not each
/// of these addresses has a number. Whether anybody may see it, `is_hidden` says.
pub fn callers(request: &Request) -> Vec<Uri> {
    let asserted = values(&request.headers, Name::PAssertedIdentity);
    let from = [Address::read(&request.from)];
    let all = asserted
        .chain(calling(request))
        .chain(from.into_iter().flatten());
    all.filter_map(|address| Uri::read(address.uri)).collect()
}

/// Whether the caller does not want to be seen (RFC 3323, RFC 3325).
pub fn is_hidden(request: &Request) -> bool {
    let is = |word: &str, known: &[&str]| known.iter().any(|it| it.eq_ignore_ascii_case(word));
    let wishes = request.headers.all(Name::Privacy);
    let mut wishes = wishes.flat_map(|line| line.split([';', ',']));
    let mut remote = calling(request).filter_map(|address| address.param("privacy"));
    // Behind a dash is only who hides it.
    let hides = |wish: &str| {
        is(
            wish.split('-').next().unwrap_or_default().trim(),
            &["full", "uri"],
        )
    };
    wishes.any(|wish| is(wish.trim(), &["id", "user", "header"]))
        || remote.any(|wishes| wishes.trim_matches('"').split(',').any(hides))
        || is_anonymous(&request.from)
}

/// Whether a `From` says it, in the name or in the address.
fn is_anonymous(from: &str) -> bool {
    const ANONYMOUS: &str = "anonymous";
    let name = from.split('<').next().unwrap_or_default();
    let name = name.trim().trim_matches('"').trim();
    let uri = Address::read(from).and_then(|address| Uri::read(address.uri));
    name.eq_ignore_ascii_case(ANONYMOUS)
        || uri.is_some_and(|uri| {
            let user = uri.user.as_deref();
            user.is_some_and(|user| user.eq_ignore_ascii_case(ANONYMOUS))
                || &*uri.host == "anonymous.invalid"
        })
}

/// `Remote-Party-ID` can also say who is called.
fn calling(request: &Request) -> impl Iterator<Item = Address<'_>> {
    values(&request.headers, Name::RemotePartyId).filter(|address| {
        let party = address.param("party");
        party.is_none_or(|party| party.trim_matches('"').eq_ignore_ascii_case("calling"))
    })
}

fn values(headers: &Headers, name: Name) -> impl Iterator<Item = Address<'_>> {
    let lines = headers.all(name).filter_map(|line| split(line, ','));
    lines.flatten().filter_map(Address::read)
}

#[cfg(test)]
mod tests;
