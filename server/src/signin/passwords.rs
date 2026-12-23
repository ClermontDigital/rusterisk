//! Stores and checks passwords with Argon2id, which takes a lot of memory and time on purpose.
//! Only a few run at once, so that a flood of sign-ins cannot take the machine away from others.

use std::sync::Arc;

use argon2::{
    Argon2,
    password_hash::{Error, PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use tokio::sync::Semaphore;

use crate::{random, types::Password};

/// Who is waiting. Each has places of its own, so that strangers keep nobody else waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Stranger,
    /// A browser that someone has signed in with before.
    KnownBrowser,
    /// Someone who is signed in, or who holds a setup code.
    Confirmation,
}

/// For each kind of place. One takes 19 MiB of memory.
const PLACES: usize = 2;

pub struct Passwords {
    strangers: Arc<Semaphore>,
    known_browsers: Arc<Semaphore>,
    confirmations: Arc<Semaphore>,
    /// The hash of a password that nobody knows.
    decoy: String,
}

/// Hashing failed, which only a damaged hash in the database can cause.
#[derive(Debug, thiserror::Error)]
#[error("cannot hash a password: {0}")]
pub struct HashError(String);

impl From<Error> for HashError {
    fn from(error: Error) -> Self {
        Self(error.to_string())
    }
}

impl Passwords {
    pub fn new() -> Result<Self, HashError> {
        let places = || Arc::new(Semaphore::new(PLACES));
        Ok(Self {
            strangers: places(),
            known_browsers: places(),
            confirmations: places(),
            decoy: hash(&random::hex::<32>())?,
        })
    }

    pub async fn hash(&self, place: Place, password: &Password) -> Result<String, HashError> {
        let password = password.expose().to_owned();
        self.run(place, move || hash(&password)).await
    }

    /// Without a stored hash it does the same work and says no, so that the time says nothing
    /// about which names exist.
    pub async fn verify(
        &self,
        place: Place,
        password: &Password,
        stored: Option<&str>,
    ) -> Result<bool, HashError> {
        let exists = stored.is_some();
        let stored = stored.unwrap_or(&self.decoy).to_owned();
        let password = password.expose().to_owned();
        let same = self.run(place, move || verify(&password, &stored)).await?;
        Ok(same && exists)
    }

    async fn run<T: Send + 'static>(
        &self,
        place: Place,
        work: impl FnOnce() -> Result<T, HashError> + Send + 'static,
    ) -> Result<T, HashError> {
        let stopped = |_| HashError("the service is stopping".into());
        let permit = self.places(place).clone().acquire_owned().await;
        let permit = permit.map_err(stopped)?;
        let work = tokio::task::spawn_blocking(move || {
            // Held here, because the work goes on when the caller hangs up.
            let _permit = permit;
            work()
        });
        work.await.map_err(|error| HashError(error.to_string()))?
    }

    fn places(&self, place: Place) -> &Arc<Semaphore> {
        match place {
            Place::Stranger => &self.strangers,
            Place::KnownBrowser => &self.known_browsers,
            Place::Confirmation => &self.confirmations,
        }
    }
}

/// Argon2id with the settings that OWASP recommends: 19 MiB, two passes and one lane.
fn hash(password: &str) -> Result<String, HashError> {
    Ok(Argon2::default()
        .hash_password(password.as_bytes())?
        .to_string())
}

/// Whether a password can be checked against this, or whether it was damaged.
pub fn is_hash(stored: &str) -> bool {
    PasswordHash::new(stored).is_ok()
}

fn verify(password: &str, stored: &str) -> Result<bool, HashError> {
    let stored = PasswordHash::new(stored).map_err(|error| HashError(error.to_string()))?;
    match Argon2::default().verify_password(password.as_bytes(), &stored) {
        Ok(()) => Ok(true),
        Err(Error::PasswordInvalid) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::timeout;

    use super::*;

    fn password(text: &str) -> Password {
        Password::presented(text)
    }

    #[tokio::test]
    async fn hashes_are_argon2id_and_salted() {
        let passwords = Passwords::new().unwrap();
        let (right, wrong) = (password("correct horse"), password("correct house"));
        let place = Place::Stranger;
        let first = passwords.hash(place, &right).await.unwrap();
        assert!(
            first.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{first}"
        );
        assert_ne!(first, passwords.hash(place, &right).await.unwrap());
        assert!(passwords.verify(place, &right, Some(&first)).await.unwrap());
        assert!(!passwords.verify(place, &wrong, Some(&first)).await.unwrap());
        assert!(!passwords.verify(place, &right, None).await.unwrap());
        assert!(
            passwords
                .verify(place, &right, Some("damaged"))
                .await
                .is_err()
        );
    }

    /// Not measured with a clock, because other work on the machine would make that fail at random.
    #[tokio::test]
    async fn an_unknown_name_takes_as_much_work_as_a_wrong_password() {
        let mut passwords = Passwords::new().unwrap();
        let guess = password("guess");
        let stored = passwords.hash(Place::Stranger, &guess).await.unwrap();
        // How much work a hash takes is written before its salt.
        let work = |hash: &str| hash.split('$').take(4).collect::<Vec<_>>().join("$");
        assert_eq!(work(&passwords.decoy), work(&stored));
        // Only an error shows that the decoy was really read.
        passwords.decoy = "damaged".into();
        let unknown = passwords.verify(Place::Stranger, &guess, None).await;
        assert!(unknown.is_err());
    }

    #[tokio::test]
    async fn strangers_wait_for_each_other_and_nobody_else_waits_for_them() {
        let passwords = Passwords::new().unwrap();
        let all = u32::try_from(PLACES).unwrap();
        for busy in [Place::Stranger, Place::KnownBrowser, Place::Confirmation] {
            let _held = passwords.places(busy).clone().acquire_many_owned(all).await;
            for place in [Place::Stranger, Place::KnownBrowser, Place::Confirmation] {
                let guess = password("guess");
                let answer = passwords.verify(place, &guess, None);
                let limit = if place == busy { 200 } else { 20_000 };
                let answer = timeout(Duration::from_millis(limit), answer).await;
                assert_eq!(answer.is_err(), place == busy, "{place:?} while {busy:?}");
            }
        }
    }
}
