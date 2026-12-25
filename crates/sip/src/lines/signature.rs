//! Signs what a provider wants to have signed, as in RFC 3261, 22, with MD5 or SHA-256.

use std::fmt;

use link::TrunkSignIn;
use md5::{Digest, Md5};
use sha2::Sha256;
use types::{Random, Secret};

use crate::{
    auth::hex,
    message::{Name, Response},
    provider::{Challenge, challenges},
};

/// What a line signs with. Whoever may still have to sign when the line has left the site keeps one
/// of its own.
#[derive(Debug, Clone)]
pub struct Signer {
    user: Box<str>,
    password: Secret,
    /// What was signed last, and how often. A provider can send the same one again.
    nonce: Box<str>,
    count: u32,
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
    pub fn new(sign_in: &TrunkSignIn) -> Self {
        Self {
            user: sign_in.user.clone(),
            password: sign_in.password.clone(),
            nonce: "".into(),
            count: 0,
        }
    }

    /// `reply` is the 401 or 407 to a request for `uri`, and `before` says how often that request
    /// has gone out with a signature already.
    pub fn sign(
        &mut self,
        reply: &Response,
        uri: &str,
        before: u32,
        random: &mut dyn Random,
    ) -> Result<Signature, NotSigned> {
        let (theirs, name) = match reply.code {
            407 => (Name::ProxyAuthenticate, "Proxy-Authorization"),
            _ => (Name::WwwAuthenticate, "Authorization"),
        };
        let mut why = "it wants a signature and does not say which";
        let known = challenges(&reply.headers, theirs).find_map(|challenge| {
            why = "it wants a kind of signature that we do not have";
            let hash = Hash::named(challenge.algorithm.unwrap_or("MD5"))?;
            Some((challenge, hash, has_qop(&challenge)?))
        });
        let (challenge, hash, has_qop) = known.ok_or(NotSigned::Impossible(why))?;
        // RFC 3261, 22.1: never again with what was just refused.
        if before > 1 || (before == 1 && !challenge.is_stale) {
            return Err(NotSigned::Refused);
        }
        self.count = match *self.nonce == *challenge.nonce {
            true => self.count.saturating_add(1),
            false => 1,
        };
        self.nonce = challenge.nonce.into();
        let mut own = [0; 8];
        random.fill(&mut own);
        let once = has_qop.then(|| (format!("{:08x}", self.count), hex(&own)));
        let method = reply.method.as_str();
        let value = self.value(&challenge, hash, once, [method, uri]);
        Ok(Signature { name, value })
    }

    /// `once`: the counter and a word of ours, if the challenge has a `qop`.
    fn value(
        &self,
        challenge: &Challenge<'_>,
        hash: Hash,
        once: Option<(String, String)>,
        request: [&str; 2],
    ) -> String {
        let Challenge { realm, nonce, .. } = challenge;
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
        if let Some(algorithm) = challenge.algorithm {
            value += &format!(", algorithm={algorithm}");
        }
        if let Some((count, own)) = once {
            value += &format!(", qop=auth, nc={count}, cnonce=\"{own}\"");
        }
        if let Some(opaque) = challenge.opaque {
            value += &format!(", opaque=\"{opaque}\"");
        }
        value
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
