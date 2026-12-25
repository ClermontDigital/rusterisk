//! Stores and checks passwords with Argon2id, which takes a lot of memory and time on purpose.
//! Only a few run at once, so that a flood of sign-ins cannot take the machine away from others.

use std::sync::Arc;

use argon2::{
    Argon2,
    password_hash::{Error, PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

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
/// How many strangers wait for one of theirs, so that none of them waits for long.
const STRANGERS_WAITING: usize = 64;

/// Somebody who may wait for a place, until there is one.
#[derive(Debug)]
pub struct Turn {
    place: Place,
    _waits: Option<OwnedSemaphorePermit>,
}

pub struct Passwords {
    strangers: Arc<Semaphore>,
    strangers_waiting: Arc<Semaphore>,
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
            strangers_waiting: Arc::new(Semaphore::new(STRANGERS_WAITING)),
            known_browsers: places(),
            confirmations: places(),
            decoy: hash(&random::hex::<32>())?,
        })
    }

    /// `None` when too many strangers wait already.
    pub fn turn(&self, place: Place) -> Option<Turn> {
        let waits = match place {
            Place::Stranger => Some(self.strangers_waiting.clone().try_acquire_owned().ok()?),
            Place::KnownBrowser | Place::Confirmation => None,
        };
        Some(Turn {
            place,
            _waits: waits,
        })
    }

    /// For a new password, which a stranger never sets.
    pub async fn hash(&self, password: &Password) -> Result<String, HashError> {
        let password = password.expose().to_owned();
        let turn = Turn {
            place: Place::Confirmation,
            _waits: None,
        };
        self.run(turn, move || hash(&password)).await
    }

    /// Without a stored hash it does the same work and says no, so that the time says nothing
    /// about which names exist.
    pub async fn verify(
        &self,
        turn: Turn,
        password: &Password,
        stored: Option<&str>,
    ) -> Result<bool, HashError> {
        let exists = stored.is_some();
        let stored = stored.unwrap_or(&self.decoy).to_owned();
        let password = password.expose().to_owned();
        let same = self.run(turn, move || verify(&password, &stored)).await?;
        Ok(same && exists)
    }

    async fn run<T: Send + 'static>(
        &self,
        turn: Turn,
        work: impl FnOnce() -> Result<T, HashError> + Send + 'static,
    ) -> Result<T, HashError> {
        let stopped = |_| HashError("the service is stopping".into());
        let permit = self.places(turn.place).clone().acquire_owned().await;
        let permit = permit.map_err(stopped)?;
        // The next one can wait now.
        drop(turn);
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
    use std::{sync::mpsc, time::Duration};

    use tokio::{sync::oneshot, time::timeout};

    use super::*;

    fn password(text: &str) -> Password {
        Password::presented(text)
    }

    #[tokio::test]
    async fn hashes_are_argon2id_and_salted() {
        let passwords = Passwords::new().unwrap();
        let (right, wrong) = (password("correct horse"), password("correct house"));
        let first = passwords.hash(&right).await.unwrap();
        assert!(
            first.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{first}"
        );
        assert_ne!(first, passwords.hash(&right).await.unwrap());
        let verify = async |password: &Password, stored: Option<&str>| {
            let turn = passwords.turn(Place::Stranger).unwrap();
            passwords.verify(turn, password, stored).await
        };
        assert!(verify(&right, Some(&first)).await.unwrap());
        assert!(!verify(&wrong, Some(&first)).await.unwrap());
        assert!(!verify(&right, None).await.unwrap());
        assert!(verify(&right, Some("damaged")).await.is_err());
    }

    /// Not measured with a clock, because other work on the machine would make that fail at random.
    #[tokio::test]
    async fn an_unknown_name_takes_as_much_work_as_a_wrong_password() {
        let mut passwords = Passwords::new().unwrap();
        let guess = password("guess");
        let stored = passwords.hash(&guess).await.unwrap();
        // How much work a hash takes is written before its salt.
        let work = |hash: &str| hash.split('$').take(4).collect::<Vec<_>>().join("$");
        assert_eq!(work(&passwords.decoy), work(&stored));
        // Only an error shows that the decoy was really read.
        passwords.decoy = "damaged".into();
        let turn = passwords.turn(Place::Stranger).unwrap();
        let unknown = passwords.verify(turn, &guess, None).await;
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
                let turn = passwords.turn(place).unwrap();
                let answer = passwords.verify(turn, &guess, None);
                let limit = if place == busy { 200 } else { 20_000 };
                let answer = timeout(Duration::from_millis(limit), answer).await;
                assert_eq!(answer.is_err(), place == busy, "{place:?} while {busy:?}");
            }
        }
    }

    /// As many as there are.
    fn turns(passwords: &Passwords) -> Vec<Turn> {
        let more = |_| passwords.turn(Place::Stranger);
        (0..100).map_while(more).collect()
    }

    #[tokio::test]
    async fn whoever_has_a_place_lets_the_next_stranger_wait() {
        let passwords = Passwords::new().unwrap();
        let mut waiting = turns(&passwords);
        assert_eq!(waiting.len(), 64);
        for place in [Place::KnownBrowser, Place::Confirmation] {
            assert!(passwords.turn(place).is_some(), "{place:?}");
        }
        let (begins, begun) = oneshot::channel();
        let (end, ends) = mpsc::channel::<()>();
        let check = passwords.run(waiting.pop().unwrap(), move || {
            begins.send(()).unwrap();
            ends.recv().map_err(|error| HashError(error.to_string()))
        });
        let meanwhile = async {
            begun.await.unwrap();
            assert_eq!(turns(&passwords).len(), 1);
            end.send(()).unwrap();
        };
        let (checked, ()) = tokio::join!(check, meanwhile);
        checked.unwrap();
        // Whoever hangs up waits no more.
        drop(waiting);
        assert_eq!(turns(&passwords).len(), 64);
    }
}
