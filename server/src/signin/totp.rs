//! Codes from an authenticator app (RFC 6238).

use std::time::{SystemTime, UNIX_EPOCH};

use totp_rs::{Builder, Secret, Totp};

use crate::{random, types::AccountName};

/// What an authenticator app and this service share. 160 bits.
pub struct TotpSecret([u8; 20]);

impl TotpSecret {
    pub fn generate() -> Self {
        Self(random::bytes())
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        bytes.try_into().ok().map(Self)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// For someone who types it into the app instead of scanning the QR code.
    pub fn base32(&self) -> String {
        Secret::new_stack(self.0).to_base32()
    }

    /// What the QR code holds. An account name has no characters that would need escaping.
    pub fn url(&self, name: &AccountName) -> String {
        format!(
            "otpauth://totp/Rusterisk:{name}?secret={}&issuer=Rusterisk",
            self.base32()
        )
    }

    /// The half minute that this code belongs to, if that is the current one or next to it.
    /// Whoever calls this makes sure that the code was not used before.
    pub fn step(&self, code: &str, now: SystemTime) -> Option<i64> {
        // Apps show the code in two groups.
        let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        let now = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
        let step = self.totp().check(&code, now)?;
        i64::try_from(step).ok()
    }

    /// Six digits, SHA-1 and 30 seconds, because some apps ignore anything else without a word.
    fn totp(&self) -> Totp {
        Builder::new()
            .with_digits(6)
            .with_step_duration(30)
            .with_skew(1)
            .with_secret(Secret::new_stack(self.0))
            .build_noncompliant()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// The secret and two of the codes in RFC 6238, appendix B, cut to six digits.
    #[test]
    fn known_codes() {
        let secret = TotpSecret(*b"12345678901234567890");
        assert_eq!(secret.step("287082", at(59)), Some(1));
        assert_eq!(secret.step("081804", at(1_111_111_109)), Some(37_037_036));
        assert_eq!(secret.step("081 804", at(1_111_111_109)), Some(37_037_036));
        assert_eq!(secret.base32(), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
    }

    #[test]
    fn a_code_works_in_its_half_minute_and_the_ones_beside_it() {
        let secret = TotpSecret(*b"12345678901234567890");
        // 1,111,111,109 is one second before the end of its half minute.
        for (seconds, works) in [
            (1_111_111_049, false),
            (1_111_111_050, true),
            (1_111_111_080, true),
            (1_111_111_139, true),
            (1_111_111_140, false),
        ] {
            let step = secret.step("081804", at(seconds));
            assert_eq!(step.is_some(), works, "{seconds}");
        }
    }

    #[test]
    fn anything_else_is_not_a_code() {
        let secret = TotpSecret(*b"12345678901234567890");
        for code in [
            "",
            "0",
            "81804",
            "0818041",
            "07081804",
            "08180a",
            "+81804",
            "０８１８０４",
        ] {
            assert_eq!(secret.step(code, at(1_111_111_109)), None, "{code}");
        }
    }

    #[test]
    fn the_app_is_told_who_and_where() {
        let secret = TotpSecret(*b"12345678901234567890");
        assert_eq!(
            secret.url(&AccountName::parse("alice").unwrap()),
            "otpauth://totp/Rusterisk:alice?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ\
             &issuer=Rusterisk"
        );
        assert_ne!(TotpSecret::generate().0, TotpSecret::generate().0);
    }
}
