//! Keeps authenticator secrets unreadable in the database. Unlike a password, such a secret is
//! needed as it is to check a code, so it cannot be hashed. The key is in a file of its own.

use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};

use super::totp::TotpSecret;
use crate::{random, types::AccountId};

/// XChaCha20-Poly1305 has room for random nonces.
const NONCE_BYTES: usize = 24;

pub struct Vault(XChaCha20Poly1305);

impl Vault {
    pub fn new(key: [u8; 32]) -> Self {
        Self(XChaCha20Poly1305::new(&key.into()))
    }

    /// Works only for this account: a row that someone copied to another one is refused.
    pub fn seal(&self, account: &AccountId, secret: &TotpSecret) -> Vec<u8> {
        let nonce: [u8; NONCE_BYTES] = random::bytes();
        let payload = Payload {
            msg: secret.as_bytes(),
            aad: account.as_str().as_bytes(),
        };
        let sealed = self.0.encrypt(&XNonce::from(nonce), payload);
        let sealed = sealed.expect("20 bytes are not too many to encrypt");
        [&nonce[..], &sealed].concat()
    }

    /// `None` if this was sealed with another key or for another account, or was changed.
    pub fn open(&self, account: &AccountId, sealed: &[u8]) -> Option<TotpSecret> {
        let (nonce, sealed) = sealed.split_first_chunk::<NONCE_BYTES>()?;
        let payload = Payload {
            msg: sealed,
            aad: account.as_str().as_bytes(),
        };
        let secret = self.0.decrypt(&XNonce::from(*nonce), payload).ok()?;
        TotpSecret::from_bytes(&secret)
    }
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
