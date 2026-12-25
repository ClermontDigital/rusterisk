//! Signs what a provider wants to have signed, as in RFC 3261, 22, with MD5 or SHA-256.
//!
//! A machine at the edge can ask for one signature and the one behind it for another. So all that a
//! request was asked for goes with it. But nothing that a provider says makes us repeat a request
//! without end.

use std::fmt;

use link::{TrunkPassword, TrunkSignIn};
use md5::{Digest, Md5};
use sha2::Sha256;
use types::{Random, Secret};

use crate::{
    auth::hex,
    message::{Name, Response},
    provider::{Challenge, challenges},
};

/// How often one request goes out with a signature. Together with the first time, without one, that
/// is three times.
const MOST_SIGNED: u32 = 2;
/// Of so many nonces it is known how often they were signed.
const NONCES: usize = 4;

/// What a line signs with. Whoever may still have to sign when the line has left the site keeps one
/// of its own.
#[derive(Debug, Clone)]
pub struct Signer {
    user: Box<str>,
    password: Secret,
    /// What was signed last, and how often. A provider can send the same one again.
    nonces: Vec<(Box<str>, u32)>,
}

/// What one request was asked for so far. A new request begins with an empty one.
#[derive(Debug, Clone, Default)]
pub struct Asked {
    /// One for each kind of header and each realm.
    all: Vec<Wish>,
    /// How often it has gone out with a signature.
    signed: u32,
    was_stale: bool,
}

#[derive(Debug, Clone)]
struct Wish {
    header: &'static str,
    /// The parts of the challenge, as they came.
    realm: Box<str>,
    nonce: Box<str>,
    opaque: Option<Box<str>>,
    algorithm: Option<Box<str>>,
    hash: Hash,
    has_qop: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotSigned {
    /// It has our signature, and that is not good enough. With the same one again it could shut us
    /// out.
    Refused,
    /// The text is ours, so it is safe in a log.
    Impossible(&'static str),
}

/// A header for the same request, which goes out once more with it.
#[derive(Clone, PartialEq, Eq)]
pub struct Signature {
    pub name: &'static str,
    pub value: String,
}

/// Whoever reads the value can try passwords on it.
impl fmt::Debug for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Signature").field(&self.name).finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hash {
    Md5,
    Sha256,
}

impl Hash {
    fn named(name: &str) -> Option<Self> {
        match &*name.to_ascii_uppercase() {
            "MD5" => Some(Self::Md5),
            "SHA-256" => Some(Self::Sha256),
            _ => None,
        }
    }

    /// Of these parts with colons between them.
    fn of(self, parts: &[&str]) -> String {
        let text = parts.join(":");
        match self {
            Self::Md5 => hex(&Md5::digest(text)),
            Self::Sha256 => hex(&Sha256::digest(text)),
        }
    }
}

impl Signer {
    /// `None` as long as nobody knows the password.
    pub fn new(sign_in: &TrunkSignIn) -> Option<Self> {
        let TrunkPassword::This(password) = &sign_in.password else {
            return None;
        };
        Some(Self {
            user: sign_in.user.clone(),
            password: password.clone(),
            nonces: Vec::new(),
        })
    }

    /// `reply` is the 401 or 407 to a request for `uri`, and `asked` is that of the same request.
    /// It goes out again with all of these.
    pub fn sign(
        &mut self,
        asked: &mut Asked,
        reply: &Response,
        uri: &str,
        random: &mut dyn Random,
    ) -> Result<Vec<Signature>, NotSigned> {
        let (theirs, header) = match reply.code {
            407 => (Name::ProxyAuthenticate, "Proxy-Authorization"),
            _ => (Name::WwwAuthenticate, "Authorization"),
        };
        let mut why = "it wants a signature and does not say which";
        let known = challenges(&reply.headers, theirs).find_map(|challenge| {
            why = "it wants a kind of signature that we do not have";
            Some((Wish::new(header, &challenge)?, challenge.is_stale))
        });
        let (wish, is_stale) = known.ok_or(NotSigned::Impossible(why))?;
        asked.add(wish, is_stale)?;
        let request = [reply.method.as_str(), uri];
        let signed = asked.all.iter().map(|wish| {
            let once = wish.has_qop.then(|| {
                let mut own = [0; 8];
                random.fill(&mut own);
                (format!("{:08x}", self.count(&wish.nonce)), hex(&own))
            });
            Signature {
                name: wish.header,
                value: self.value(wish, once, request),
            }
        });
        Ok(signed.collect())
    }

    /// How often this one is signed now.
    fn count(&mut self, nonce: &str) -> u32 {
        let known = self.nonces.iter().position(|(known, _)| **known == *nonce);
        let before = known.map_or(0, |n| self.nonces.remove(n).1);
        if self.nonces.len() >= NONCES {
            self.nonces.remove(0);
        }
        let count = before.saturating_add(1);
        self.nonces.push((nonce.into(), count));
        count
    }

    /// `once`: the counter and a word of ours, if the challenge has a `qop`.
    fn value(&self, wish: &Wish, once: Option<(String, String)>, request: [&str; 2]) -> String {
        let Wish {
            realm, nonce, hash, ..
        } = wish;
        let (user, [_, uri]) = (&*self.user, request);
        let secret = hash.of(&[user, &without_slashes(realm), self.password.expose()]);
        let (what, plain_nonce) = (hash.of(&request), without_slashes(nonce));
        let response = match &once {
            Some((count, own)) => hash.of(&[&secret, &plain_nonce, count, own, "auth", &what]),
            None => hash.of(&[&secret, &plain_nonce, &what]),
        };
        // The site lets no quote and no slash into the name of a user.
        let mut value = format!(
            "Digest username=\"{user}\", realm=\"{realm}\", nonce=\"{nonce}\", uri=\"{uri}\", \
             response=\"{response}\""
        );
        if let Some(algorithm) = &wish.algorithm {
            value += &format!(", algorithm={algorithm}");
        }
        if let Some((count, own)) = once {
            value += &format!(", qop=auth, nc={count}, cnonce=\"{own}\"");
        }
        if let Some(opaque) = &wish.opaque {
            value += &format!(", opaque=\"{opaque}\"");
        }
        value
    }
}

impl Asked {
    /// RFC 3261, 22.1: never again with what was just refused. If only the nonce was too old, once.
    fn add(&mut self, wish: Wish, is_stale: bool) -> Result<(), NotSigned> {
        let mut all = self.all.iter_mut();
        let known = all.find(|it| it.header == wish.header && it.realm == wish.realm);
        let is_refused = known.is_some() && (!is_stale || self.was_stale);
        if is_refused || self.signed >= MOST_SIGNED {
            return Err(NotSigned::Refused);
        }
        self.signed += 1;
        match known {
            Some(known) => {
                self.was_stale = true;
                *known = wish;
            }
            None => self.all.push(wish),
        }
        Ok(())
    }
}

impl Wish {
    /// `None`: we cannot sign that.
    fn new(header: &'static str, challenge: &Challenge<'_>) -> Option<Self> {
        Some(Self {
            header,
            realm: challenge.realm.into(),
            nonce: challenge.nonce.into(),
            opaque: challenge.opaque.map(Into::into),
            algorithm: challenge.algorithm.map(Into::into),
            hash: Hash::named(challenge.algorithm.unwrap_or("MD5"))?,
            has_qop: has_qop(challenge)?,
        })
    }
}

/// `None` if it wants the body to be signed as well, which we cannot do.
fn has_qop(challenge: &Challenge<'_>) -> Option<bool> {
    let Some(qop) = challenge.qop.filter(|qop| !qop.trim().is_empty()) else {
        return Some(false);
    };
    let mut all = qop.split(',');
    all.any(|one| one.trim().eq_ignore_ascii_case("auth"))
        .then_some(true)
}

/// The text that stands between quotes, as RFC 7616 wants it to be signed.
fn without_slashes(quoted: &str) -> String {
    let mut text = String::new();
    let mut rest = quoted.chars();
    while let Some(c) = rest.next() {
        text.push(match c {
            '\\' => rest.next().unwrap_or(c),
            c => c,
        });
    }
    text
}

#[cfg(test)]
mod tests;
