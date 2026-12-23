//! An authenticator that is being added. Nothing is saved until it has shown a right code, so
//! until then this is kept in memory only.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant, SystemTime},
};

use super::totp::TotpSecret;
use crate::types::{AccountId, AccountName, EnrolmentId, SecretHash};

const LIFE: Duration = Duration::from_secs(10 * 60);
const WRONG_CODES: u8 = 5;

/// What happens once the authenticator works.
pub enum Purpose {
    /// Someone with a setup code gets an account.
    Account(NewAccount),
    /// Someone who is signed in replaces the authenticator.
    Replace {
        account: AccountId,
        session: SecretHash,
    },
}

pub struct NewAccount {
    pub setup_code: SecretHash,
    pub id: AccountId,
    pub name: AccountName,
    pub password_hash: String,
}

impl Purpose {
    /// One setup code or session has one enrolment, so there are never many.
    fn is_for_the_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Account(a), Self::Account(b)) => a.setup_code.matches(&b.setup_code),
            (Self::Replace { session: a, .. }, Self::Replace { session: b, .. }) => a.matches(b),
            _ => false,
        }
    }
}

struct Enrolment {
    purpose: Purpose,
    secret: TotpSecret,
    started: Instant,
    wrong_codes: u8,
}

/// An authenticator that works.
pub struct Enrolled {
    pub purpose: Purpose,
    pub secret: TotpSecret,
    /// The half minute of the code that proved it. That code has now been used.
    pub step: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Never existed, took too long, or belongs to something else.
    Unknown,
    WrongCode,
    /// The last of them. It has to be started again.
    TooManyWrongCodes,
}

#[derive(Default)]
pub struct Enrolments {
    /// By the hash of the ID, because the ID is a secret.
    open: Mutex<HashMap<String, Enrolment>>,
}

impl Enrolments {
    pub fn start(&self, purpose: Purpose, secret: TotpSecret, now: Instant) -> EnrolmentId {
        let id = EnrolmentId::generate();
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|_, other| {
            now.duration_since(other.started) < LIFE && !other.purpose.is_for_the_same(&purpose)
        });
        let enrolment = Enrolment {
            purpose,
            secret,
            started: now,
            wrong_codes: 0,
        };
        open.insert(SecretHash::of(id.expose()).to_hex(), enrolment);
        id
    }

    /// With a right code this ends the enrolment, so only one request can have it.
    pub fn finish(
        &self,
        id: &str,
        code: &str,
        is_mine: impl Fn(&Purpose) -> bool,
        now: Instant,
        clock: SystemTime,
    ) -> Result<Enrolled, Refused> {
        let id = SecretHash::of(id).to_hex();
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let enrolment = open
            .get_mut(&id)
            .filter(|found| now.duration_since(found.started) < LIFE && is_mine(&found.purpose))
            .ok_or(Refused::Unknown)?;
        let Some(step) = enrolment.secret.step(code, clock) else {
            enrolment.wrong_codes += 1;
            if enrolment.wrong_codes < WRONG_CODES {
                return Err(Refused::WrongCode);
            }
            open.remove(&id);
            return Err(Refused::TooManyWrongCodes);
        };
        let Enrolment {
            purpose, secret, ..
        } = open.remove(&id).ok_or(Refused::Unknown)?;
        Ok(Enrolled {
            purpose,
            secret,
            step,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::*;

    /// A secret from RFC 6238, and a time and code that belong together.
    const SECRET: &[u8] = b"12345678901234567890";
    const CODE: &str = "081804";

    fn clock() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_111_111_109)
    }

    fn start(enrolments: &Enrolments, session: &str, now: Instant) -> EnrolmentId {
        let purpose = Purpose::Replace {
            account: AccountId::generate(),
            session: SecretHash::of(session),
        };
        let secret = TotpSecret::from_bytes(SECRET).unwrap();
        enrolments.start(purpose, secret, now)
    }

    fn finish(
        enrolments: &Enrolments,
        id: &EnrolmentId,
        code: &str,
        now: Instant,
    ) -> Result<i64, Refused> {
        enrolments
            .finish(id.expose(), code, |_| true, now, clock())
            .map(|enrolled| enrolled.step)
    }

    #[test]
    fn a_right_code_ends_it() {
        let (enrolments, now) = (Enrolments::default(), Instant::now());
        let id = start(&enrolments, "a", now);
        assert_eq!(finish(&enrolments, &id, CODE, now), Ok(37_037_036));
        assert_eq!(finish(&enrolments, &id, CODE, now), Err(Refused::Unknown));
    }

    #[test]
    fn it_lasts_ten_minutes() {
        let (enrolments, now) = (Enrolments::default(), Instant::now());
        for (seconds, expected) in [(599, Ok(37_037_036)), (600, Err(Refused::Unknown))] {
            let id = start(&enrolments, "a", now);
            let later = now + Duration::from_secs(seconds);
            assert_eq!(finish(&enrolments, &id, CODE, later), expected);
        }
    }

    #[test]
    fn five_wrong_codes_end_it() {
        let (enrolments, now) = (Enrolments::default(), Instant::now());
        let id = start(&enrolments, "a", now);
        for _ in 0..4 {
            let wrong = finish(&enrolments, &id, "000000", now);
            assert_eq!(wrong, Err(Refused::WrongCode));
        }
        let last = finish(&enrolments, &id, "000000", now);
        assert_eq!(last, Err(Refused::TooManyWrongCodes));
        assert_eq!(finish(&enrolments, &id, CODE, now), Err(Refused::Unknown));
    }

    #[test]
    fn it_belongs_to_whoever_started_it() {
        let (enrolments, now) = (Enrolments::default(), Instant::now());
        let id = start(&enrolments, "a", now);
        let other = enrolments.finish(id.expose(), CODE, |_| false, now, clock());
        assert!(matches!(other, Err(Refused::Unknown)));
        assert!(finish(&enrolments, &id, CODE, now).is_ok());
    }

    #[test]
    fn starting_again_ends_the_one_before() {
        let (enrolments, now) = (Enrolments::default(), Instant::now());
        let first = start(&enrolments, "a", now);
        let other = start(&enrolments, "b", now);
        let second = start(&enrolments, "a", now);
        assert_eq!(
            finish(&enrolments, &first, CODE, now),
            Err(Refused::Unknown)
        );
        assert!(finish(&enrolments, &other, CODE, now).is_ok());
        assert!(finish(&enrolments, &second, CODE, now).is_ok());
    }
}
