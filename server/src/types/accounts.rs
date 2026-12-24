//! What people sign in with.

use unicode_normalization::UnicodeNormalization;

use super::*;

text_type! {
    /// The name someone signs in with.
    AccountName
}

impl AccountName {
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let allowed = |b: u8| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_');
        if (1..=32).contains(&value.len()) && value.bytes().all(allowed) {
            Ok(Self(value.to_owned()))
        } else {
            Err(Invalid {
                code: "invalid_account_name",
                message: "An account name is 1 to 32 lower-case letters a to z, digits, dots, \
                          hyphens or underscores.",
            })
        }
    }
}

text_type! {
    /// Names an account in the database. Random and never used again.
    AccountId
}

impl AccountId {
    pub fn generate() -> Self {
        Self(format!("a{}", random::hex::<8>()))
    }

    /// For one that comes from the database.
    pub fn stored(value: String) -> Self {
        Self(value)
    }
}

secret_type! {
    /// A password as someone typed it.
    Password
}

/// Passwords of 12 characters and more that many people use, and so the first that are tried. They
/// are the 3,000 most used ones in `xato-net-10-million-passwords-1000000.txt` of SecLists (MIT
/// licence, see `web/public/licences/seclists.txt`), and some that this product invites.
const COMMON_PASSWORDS: &str = include_str!("common_passwords.txt");

impl Password {
    /// To compare with a stored one. Different keyboards can write the same letter differently,
    /// and this makes them equal.
    pub fn presented(value: &str) -> Self {
        Self(value.nfkc().collect())
    }

    /// To be stored from now on.
    pub fn choose(value: &str, name: &AccountName) -> Result<Self, Invalid> {
        let password = Self::presented(value);
        let length = |range: std::ops::RangeInclusive<usize>, text: &str| {
            range.contains(&text.chars().count())
        };
        // Both, because making letters equal can change how many there are.
        if !length(12..=128, value) || !length(12..=128, &password.0) {
            return Err(Invalid {
                code: "invalid_password",
                message: "A password is 12 to 128 characters. A few words in a row work well.",
            });
        }
        let lower = password.0.to_lowercase();
        if COMMON_PASSWORDS.lines().any(|common| common == lower) || lower == name.as_str() {
            return Err(Invalid {
                code: "common_password",
                message: "This password is among the first that someone would try. Choose another.",
            });
        }
        Ok(password)
    }
}

/// The hash of a code that someone may have typed: capitals, spaces and hyphens do not matter.
fn hash_typed(code: &str) -> SecretHash {
    let plain: String = code
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    SecretHash::of(&plain)
}

secret_type! {
    /// Lets one person make an account, once.
    SetupCode
}

impl SetupCode {
    const LENGTH: usize = 26;

    /// 26 characters of 5 bits each: 130 bits.
    pub fn generate() -> Self {
        Self(random::from_alphabet(CODE_ALPHABET, Self::LENGTH))
    }

    /// For one that comes from a file.
    pub fn is_valid(text: &str) -> bool {
        text.len() == Self::LENGTH && text.bytes().all(|b| CODE_ALPHABET.contains(&b))
    }

    pub fn hash(typed: &str) -> SecretHash {
        hash_typed(typed)
    }
}

secret_type! {
    /// Replaces the code from an authenticator, once.
    RecoveryCode
}

impl RecoveryCode {
    pub const PER_ACCOUNT: usize = 10;

    /// 16 characters of 5 bits each: 80 bits. In groups, because people write these down.
    pub fn generate() -> Self {
        let group = || random::from_alphabet(CODE_ALPHABET, 4);
        Self([group(), group(), group(), group()].join("-"))
    }

    pub fn hash(typed: &str) -> SecretHash {
        hash_typed(typed)
    }
}

secret_type! {
    /// What a cookie holds. 256 bits.
    CookieSecret
}

impl CookieSecret {
    pub fn generate() -> Self {
        Self(random::hex::<32>())
    }

    pub fn parse(value: &str) -> Option<Self> {
        is_lower_hex(value, 64).then(|| Self(value.to_owned()))
    }
}

secret_type! {
    /// Names an authenticator that is being added, until it has proved to work. 256 bits.
    EnrolmentId
}

impl EnrolmentId {
    pub fn generate() -> Self {
        Self(random::hex::<32>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_names() {
        let longest = "a".repeat(32);
        for good in ["a", "alice", "j.smith-2_b", "0", &longest] {
            assert_eq!(AccountName::parse(good).unwrap().as_str(), good);
        }
        let too_long = "a".repeat(33);
        for bad in [
            "", "Alice", "al ice", " alice", "é", "a@b", "a/b", "a:b", "a\n", &too_long,
        ] {
            assert!(AccountName::parse(bad).is_err(), "{bad:?}");
        }
    }

    fn choose(value: &str) -> Result<Password, &'static str> {
        let name = AccountName::parse("reception.desk").unwrap();
        Password::choose(value, &name).map_err(|invalid| invalid.code)
    }

    #[test]
    fn passwords_have_12_to_128_characters_of_any_kind() {
        for good in [
            "correct horse",
            "пароль-из-слов",
            "a\u{1f600}bcdefghijk",
            &"ab".repeat(64),
        ] {
            assert!(choose(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "elevenchars",
            "\u{fb01}\u{fb01}\u{fb01}\u{fb01}\u{fb01}\u{fb01}",
        ] {
            assert_eq!(choose(bad), Err("invalid_password"), "{bad}");
        }
        assert_eq!(
            choose(&format!("{}c", "ab".repeat(64))),
            Err("invalid_password")
        );
    }

    #[test]
    fn passwords_that_everyone_tries_are_refused() {
        for bad in [
            "password1234",
            "PassWord1234",
            "123456789012",
            "reception.desk",
            "Reception.Desk",
        ] {
            assert_eq!(choose(bad), Err("common_password"), "{bad}");
        }
        assert!(COMMON_PASSWORDS.lines().count() >= 3_000);
        for (number, common) in COMMON_PASSWORDS.lines().enumerate() {
            let line = number + 1;
            assert!(
                common.chars().count() >= 12,
                "line {line} is too short to be needed"
            );
            assert_eq!(common, common.to_lowercase(), "line {line}");
        }
    }

    #[test]
    fn a_password_is_the_same_from_every_keyboard() {
        assert_eq!(
            Password::presented("Zoe\u{308}"),
            Password::presented("Zo\u{eb}")
        );
    }

    #[test]
    fn typed_codes_are_forgiven_their_spaces_and_capitals() {
        let code = RecoveryCode::generate();
        let typed = code.expose().replace('-', " ").to_uppercase();
        assert!(RecoveryCode::hash(&typed).matches(&RecoveryCode::hash(code.expose())));
        assert!(!RecoveryCode::hash("other").matches(&RecoveryCode::hash(code.expose())));
    }

    #[test]
    fn generated_secrets_have_the_promised_size() {
        let setup = SetupCode::generate();
        assert_eq!(setup.expose().len() * 5, 130);
        assert!(SetupCode::is_valid(setup.expose()));
        let recovery = RecoveryCode::generate();
        assert_eq!(recovery.expose().replace('-', "").len() * 5, 80);
        assert_eq!(CookieSecret::generate().expose().len() * 4, 256);
        assert_eq!(EnrolmentId::generate().expose().len() * 4, 256);
    }
}
