//! Keeps authenticator secrets, and what lines sign in with, unreadable in the database. Unlike the
//! password of an account, these are needed as they are, so they cannot be hashed. The key is in a
//! file of its own.

use std::fmt;

use ::types::{Secret, TrunkId};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};

use super::totp::TotpSecret;
use crate::{
    random,
    types::{AccountId, Host},
};

/// XChaCha20-Poly1305 has room for random nonces.
const NONCE_BYTES: usize = 24;

pub struct Vault(XChaCha20Poly1305);

impl fmt::Debug for Vault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Vault")
    }
}

/// The password of a line, as it is in the database.
#[derive(Clone, PartialEq, Eq)]
pub struct SealedPassword(Vec<u8>);

impl SealedPassword {
    pub fn from_bytes(sealed: Vec<u8>) -> Self {
        Self(sealed)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for SealedPassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SealedPassword")
    }
}

impl Vault {
    pub fn new(key: [u8; 32]) -> Self {
        Self(XChaCha20Poly1305::new(&key.into()))
    }

    /// Works only for this account: a row that someone copied to another one is refused.
    pub fn seal(&self, account: &AccountId, secret: &TotpSecret) -> Vec<u8> {
        self.seal_for(account.as_str().as_bytes(), secret.as_bytes())
    }

    /// `None` if this was sealed with another key or for another account, or was changed.
    pub fn open(&self, account: &AccountId, sealed: &[u8]) -> Option<TotpSecret> {
        TotpSecret::from_bytes(&self.open_for(account.as_str().as_bytes(), sealed)?)
    }

    /// Works only for this line, and only as long as it goes to this server. Whoever can change the
    /// database could otherwise have the password sent to a server of their own.
    pub fn seal_password(&self, line: TrunkId, server: &Host, password: &Secret) -> SealedPassword {
        let sealed = self.seal_for(&for_line(line, server), password.expose().as_bytes());
        SealedPassword(sealed)
    }

    /// `None` if this was sealed with another key, for another line or server, or was changed.
    pub fn open_password(
        &self,
        line: TrunkId,
        server: &Host,
        sealed: &SealedPassword,
    ) -> Option<Secret> {
        let password = self.open_for(&for_line(line, server), &sealed.0)?;
        Secret::parse(str::from_utf8(&password).ok()?).ok()
    }

    fn seal_for(&self, whom: &[u8], secret: &[u8]) -> Vec<u8> {
        let nonce: [u8; NONCE_BYTES] = random::bytes();
        let payload = Payload {
            msg: secret,
            aad: whom,
        };
        let sealed = self.0.encrypt(&XNonce::from(nonce), payload);
        let sealed = sealed.expect("no secret is too long to encrypt");
        [&nonce[..], &sealed].concat()
    }

    fn open_for(&self, whom: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
        let (nonce, sealed) = sealed.split_first_chunk::<NONCE_BYTES>()?;
        let payload = Payload {
            msg: sealed,
            aad: whom,
        };
        self.0.decrypt(&XNonce::from(*nonce), payload).ok()
    }
}

/// Each part has its length in front, or line 17 at `35.9.1.1` would be the same as line 173 at
/// `5.9.1.1`. No ID of an account begins like this. In the name of a server, capitals make no
/// difference.
fn for_line(line: TrunkId, server: &Host) -> Vec<u8> {
    let (line, server) = (line.to_string(), server.as_str().to_ascii_lowercase());
    let parts = ["line", &line, &server].into_iter();
    let with_length = parts.flat_map(|part| {
        let length = u32::try_from(part.len()).expect("a name is short");
        [&length.to_be_bytes()[..], part.as_bytes()].concat()
    });
    with_length.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_with_the_same_key_for_the_same_account_and_unchanged() {
        let vault = Vault::new([1; 32]);
        let (alice, bob) = (AccountId::generate(), AccountId::generate());
        let secret = TotpSecret::generate();
        let sealed = vault.seal(&alice, &secret);
        let opened = vault.open(&alice, &sealed).unwrap();
        assert_eq!(opened.as_bytes(), secret.as_bytes());

        assert!(vault.open(&bob, &sealed).is_none());
        assert!(Vault::new([2; 32]).open(&alice, &sealed).is_none());
        for position in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[position] ^= 1;
            assert!(vault.open(&alice, &changed).is_none(), "{position}");
        }
        assert!(vault.open(&alice, &sealed[..10]).is_none());
        assert!(vault.open(&alice, &[]).is_none());
    }

    fn host(name: &str) -> Host {
        Host::parse(name).unwrap()
    }

    #[test]
    fn a_password_opens_only_for_the_same_line_and_server() {
        let vault = Vault::new([1; 32]);
        let password = Secret::parse("example \u{e9}").unwrap();
        let sealed = vault.seal_password(TrunkId(17), &host("35.9.1.1"), &password);
        let open = |vault: &Vault, line, server: &str, sealed: &SealedPassword| {
            vault.open_password(TrunkId(line), &host(server), sealed)
        };
        assert_eq!(
            open(&vault, 17, "35.9.1.1", &sealed),
            Some(password.clone())
        );
        for (line, server) in [(18, "35.9.1.1"), (17, "35.9.1.2"), (173, "5.9.1.1")] {
            assert_eq!(open(&vault, line, server, &sealed), None, "{line} {server}");
        }
        assert_eq!(open(&Vault::new([2; 32]), 17, "35.9.1.1", &sealed), None);
        for position in 0..sealed.as_bytes().len() {
            let mut changed = sealed.as_bytes().to_vec();
            changed[position] ^= 1;
            let changed = SealedPassword::from_bytes(changed);
            assert_eq!(open(&vault, 17, "35.9.1.1", &changed), None, "{position}");
        }
        for short in [&[][..], &sealed.as_bytes()[..NONCE_BYTES]] {
            let short = SealedPassword::from_bytes(short.to_vec());
            assert_eq!(open(&vault, 17, "35.9.1.1", &short), None);
        }

        let sealed = vault.seal_password(TrunkId(17), &host("SIP.provider.example"), &password);
        let opened = open(&vault, 17, "sip.Provider.example", &sealed);
        assert_eq!(opened, Some(password));
    }

    #[test]
    fn what_is_sealed_for_an_account_is_nothing_for_a_line() {
        let vault = Vault::new([1; 32]);
        let account = AccountId::generate();
        let sealed = vault.seal(&account, &TotpSecret::generate());
        let sealed = SealedPassword::from_bytes(sealed);
        let opened = vault.open_password(TrunkId(1), &host("sip.provider.example"), &sealed);
        assert_eq!(opened, None);
        assert!(!for_line(TrunkId(1), &host("a")).starts_with(b"l"));
    }

    #[test]
    fn a_password_is_never_printed() {
        let vault = Vault::new([1; 32]);
        let password = Secret::parse("example").unwrap();
        let sealed = vault.seal_password(TrunkId(1), &host("sip.provider.example"), &password);
        assert_eq!(format!("{vault:?} {sealed:?}"), "Vault SealedPassword");
        let has = |part: &[u8]| part == password.expose().as_bytes();
        assert!(!sealed.as_bytes().windows(7).any(has));
        let again = vault.seal_password(TrunkId(1), &host("sip.provider.example"), &password);
        assert_ne!(sealed, again);
    }

    #[test]
    fn hides_the_secret_and_never_looks_the_same() {
        let vault = Vault::new([1; 32]);
        let account = AccountId::generate();
        let secret = TotpSecret::generate();
        let sealed = vault.seal(&account, &secret);
        assert!(
            !sealed
                .windows(8)
                .any(|part| part == &secret.as_bytes()[..8])
        );
        assert_ne!(sealed, vault.seal(&account, &secret));
    }
}
