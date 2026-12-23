//! Values with rules. Each type can only be built from input that follows its rule, so code that
//! holds one does not need to check it again.

use std::fmt;

use md5::{Digest, Md5};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::random;

/// Why a value was refused. The text is safe to show to whoever sent it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct Invalid {
    pub code: &'static str,
    pub message: &'static str,
}

/// A checked piece of text.
macro_rules! text_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

/// A value that must not reach a log. Reading it takes an explicit call to `expose`.
macro_rules! secret_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq)]
        pub struct $name(String);

        impl $name {
            pub fn expose(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(hidden)"))
            }
        }
    };
}

text_type! {
    /// The number people dial to reach someone in the office.
    ExtensionNumber
}

/// Numbers that reach emergency services somewhere. An extension must never shadow one.
const EMERGENCY_NUMBERS: [&str; 10] = [
    "106", "110", "111", "112", "117", "118", "119", "911", "933", "999",
];

impl ExtensionNumber {
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let shape = (2..=6).contains(&value.len())
            && value.bytes().all(|b| b.is_ascii_digit())
            && !value.starts_with('0');
        if !shape {
            return Err(Invalid {
                code: "invalid_number",
                message: "An extension number is 2 to 6 digits and does not start with 0.",
            });
        }
        if EMERGENCY_NUMBERS.contains(&value) {
            return Err(Invalid {
                code: "emergency_number",
                message: "This is an emergency number and cannot be an extension.",
            });
        }
        Ok(Self(value.to_owned()))
    }
}

text_type! {
    /// The caller name shown on other phones.
    DisplayName
}

impl DisplayName {
    /// Asterisk keeps a caller name in 80 bytes, including the end marker. A longer one would be
    /// cut, possibly in the middle of a letter.
    const MAX_BYTES: usize = 79;

    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let allowed = |c: char| {
            c.is_alphabetic() || c.is_ascii_digit() || matches!(c, ' ' | '.' | '\'' | '-')
        };
        let valid = (1..=40).contains(&value.chars().count())
            && value.len() <= Self::MAX_BYTES
            && value.chars().all(allowed)
            && !value.starts_with(' ')
            && !value.ends_with(' ');
        if valid {
            Ok(Self(value.to_owned()))
        } else {
            Err(Invalid {
                code: "invalid_name",
                message: "A name is 1 to 40 letters, digits, spaces, dots, apostrophes or hyphens, \
                          and does not start or end with a space.",
            })
        }
    }
}

text_type! {
    /// What a phone calls itself. Shown to the admin and never given to Asterisk.
    DeviceName
}

impl DeviceName {
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        // Line separators and direction overrides are not control characters to Unicode, but can
        // make a list of devices read as something it is not.
        let hides_text = |c: char| {
            c.is_control()
                || matches!(c, '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}')
        };
        let valid = (1..=64).contains(&value.chars().count())
            && !value.chars().any(hides_text)
            && !value.trim().is_empty();
        if valid {
            Ok(Self(value.to_owned()))
        } else {
            Err(Invalid {
                code: "invalid_device_name",
                message: "A device name is 1 to 64 characters on one line.",
            })
        }
    }
}

text_type! {
    /// The SIP username of one phone. Random, so knowing an extension says nothing about it.
    DeviceUsername
}

impl DeviceUsername {
    pub fn generate() -> Self {
        Self(format!("d{}", random::hex::<8>()))
    }

    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let valid = value.len() == 17
            && value.starts_with('d')
            && value[1..]
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if valid {
            Ok(Self(value.to_owned()))
        } else {
            Err(Invalid {
                code: "invalid_username",
                message: "This is not a device username.",
            })
        }
    }
}

text_type! {
    /// The SIP realm. Part of every password digest, so each device keeps the one it was made with.
    Realm
}

impl Realm {
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let valid = (1..=64).contains(&value.len())
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
        if valid {
            Ok(Self(value.to_owned()))
        } else {
            Err(Invalid {
                code: "invalid_realm",
                message: "must be 1 to 64 letters, digits, dots or hyphens",
            })
        }
    }
}

impl Default for Realm {
    fn default() -> Self {
        Self("rusterisk".into())
    }
}

secret_type! {
    /// The password a phone signs in with. Shown once, then only its digest is kept.
    SipPassword
}

impl SipPassword {
    pub fn generate() -> Self {
        Self(random::alphanumeric(32))
    }
}

secret_type! {
    /// `md5(username:realm:password)`. Enough to sign in as the device, so it is a secret too.
    SipDigest
}

impl SipDigest {
    pub fn new(username: &DeviceUsername, realm: &Realm, password: &SipPassword) -> Self {
        let input = format!("{username}:{realm}:{}", password.expose());
        Self(random::to_hex(&Md5::digest(input)))
    }

    pub fn parse(value: &str) -> Result<Self, Invalid> {
        if is_lower_hex(value, 32) {
            Ok(Self(value.to_owned()))
        } else {
            Err(Invalid {
                code: "invalid_digest",
                message: "This is not a password digest.",
            })
        }
    }
}

secret_type! {
    /// Lets one phone pair with one extension, once.
    PairingCode
}

impl PairingCode {
    /// No letters that are easily misread, in case someone has to type it.
    const ALPHABET: &'static [u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

    /// 26 characters of 5 bits each: 130 bits.
    pub fn generate() -> Self {
        Self(random::from_alphabet(Self::ALPHABET, 26))
    }
}

secret_type! {
    /// What a paired phone proves itself with. 256 bits.
    DeviceToken
}

impl DeviceToken {
    pub fn generate() -> Self {
        Self(random::hex::<32>())
    }
}

/// The SHA-256 of a random token or code. These have far too many possible values to guess, so
/// they do not need the slow hash a password someone chose would.
#[derive(Debug, Clone)]
pub struct SecretHash([u8; 32]);

impl SecretHash {
    pub fn of(presented: &str) -> Self {
        Self(Sha256::digest(presented).into())
    }

    pub fn to_hex(&self) -> String {
        random::to_hex(&self.0)
    }

    /// Takes the same time whatever the difference is.
    pub fn matches(&self, other: &Self) -> bool {
        self.0.ct_eq(&other.0).into()
    }
}

/// Phones on a desk speak plain SIP. The app speaks WebRTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Desk,
    Mobile,
}

impl DeviceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desk => "desk",
            Self::Mobile => "mobile",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Desk, Self::Mobile]
            .into_iter()
            .find(|kind| kind.as_str() == value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Android => "android",
        }
    }

    pub fn parse(value: &str) -> Result<Self, Invalid> {
        [Self::Ios, Self::Android]
            .into_iter()
            .find(|platform| platform.as_str() == value)
            .ok_or(Invalid {
                code: "invalid_platform",
                message: "The platform is \"ios\" or \"android\".",
            })
    }
}

/// Where to send a push that wakes one phone.
#[derive(Clone, PartialEq, Eq)]
pub struct PushTarget {
    provider: &'static str,
    token: String,
    environment: &'static str,
}

impl PushTarget {
    pub fn parse(provider: &str, token: &str, environment: &str) -> Result<Self, Invalid> {
        // The APNs token becomes part of a URL path when a push is sent.
        let (provider, token_is_valid) = match provider {
            "apns" => (
                "apns",
                (64..=200).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_hexdigit()),
            ),
            "fcm" => (
                "fcm",
                (1..=4096).contains(&token.len())
                    && token
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-')),
            ),
            _ => {
                return Err(Invalid {
                    code: "invalid_provider",
                    message: "The provider is \"apns\" or \"fcm\".",
                });
            }
        };
        if !token_is_valid {
            return Err(Invalid {
                code: "invalid_push_token",
                message: "This is not a push token from that provider.",
            });
        }
        let environment = match environment {
            "sandbox" => "sandbox",
            "production" => "production",
            _ => {
                return Err(Invalid {
                    code: "invalid_environment",
                    message: "The environment is \"sandbox\" or \"production\".",
                });
            }
        };
        Ok(Self {
            provider,
            token: token.to_owned(),
            environment,
        })
    }

    pub fn provider(&self) -> &'static str {
        self.provider
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn environment(&self) -> &'static str {
        self.environment
    }
}

impl fmt::Debug for PushTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PushTarget({}, hidden)", self.provider)
    }
}

pub(crate) fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text that means something to Asterisk, SIP, AMI, SQL or a terminal.
    const HOSTILE: [&str; 20] = [
        "",
        " ",
        "a\nb",
        "a\r\nb",
        "a\0b",
        "a\u{1b}[31m",
        "a;b",
        "[a]",
        "a=b",
        "a\"b",
        "a\\b",
        "a<b>",
        "a,b",
        "a&b",
        "${EVAL(a)}",
        "#exec id",
        "a|b",
        "a(b)",
        "a\u{85}b",
        "a\u{2028}b",
    ];

    #[test]
    fn extension_numbers() {
        for good in ["10", "101", "999999", "9110", "1000"] {
            assert_eq!(ExtensionNumber::parse(good).unwrap().as_str(), good);
        }
        for bad in [
            "1",
            "1234567",
            "0101",
            "000",
            "10a",
            " 101",
            "101 ",
            "+61",
            "１０１",
            "-10",
        ] {
            assert_eq!(
                ExtensionNumber::parse(bad).unwrap_err().code,
                "invalid_number",
                "{bad}"
            );
        }
        for bad in HOSTILE {
            assert!(ExtensionNumber::parse(bad).is_err(), "{bad:?}");
        }
    }

    /// The list is read from the contract, so that the two cannot drift apart.
    #[test]
    fn emergency_numbers_are_refused() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/ARCHITECTURE.md");
        let contract = std::fs::read_to_string(path).unwrap();
        let (_, list) = contract.split_once("\nThe numbers are ").unwrap();
        let (list, _) = list.split_once(".\n").unwrap();
        let numbers: Vec<&str> = list
            .split(|c: char| !c.is_ascii_digit())
            .filter(|number| number.len() > 1)
            .collect();
        assert!(numbers.contains(&"000") && numbers.contains(&"106"));
        for number in &numbers {
            assert!(ExtensionNumber::parse(number).is_err(), "{number}");
        }
        for number in EMERGENCY_NUMBERS {
            assert!(numbers.contains(&number), "{number}");
            assert_eq!(
                ExtensionNumber::parse(number).unwrap_err().code,
                "emergency_number"
            );
        }
    }

    #[test]
    fn display_names() {
        let longest = "a".repeat(40);
        for good in [
            "Reception",
            "O'Brien",
            "J. Smith-Jones 2",
            "Zoë",
            "山田",
            &longest,
        ] {
            assert_eq!(DisplayName::parse(good).unwrap().as_str(), good);
        }
        let too_long = "a".repeat(41);
        let too_many_bytes = "ë".repeat(40);
        for bad in [
            " Reception",
            "Reception ",
            "a_b",
            "a/b",
            "a@b",
            &too_long,
            &too_many_bytes,
        ] {
            assert!(DisplayName::parse(bad).is_err(), "{bad:?}");
        }
        for bad in HOSTILE {
            assert!(DisplayName::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn device_names_allow_what_phones_are_called() {
        for good in ["Sam’s iPhone", "Pixel 9 (work)", "📱"] {
            assert!(DeviceName::parse(good).is_ok(), "{good}");
        }
        let too_long = "a".repeat(65);
        for bad in [
            "",
            "  ",
            "a\nb",
            "a\u{202E}b",
            "a\u{2028}b",
            "a\0",
            &too_long,
        ] {
            assert!(DeviceName::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn device_usernames() {
        let first = DeviceUsername::generate();
        assert_eq!(DeviceUsername::parse(first.as_str()).unwrap(), first);
        assert_ne!(first, DeviceUsername::generate());
        for bad in [
            "d3f9c2a81b7e4d60",
            "d3f9c2a81b7e4d6055",
            "D3f9c2a81b7e4d605",
            "d3F9c2a81b7e4d605",
            "e3f9c2a81b7e4d605",
            "déééééééé",
        ] {
            assert!(DeviceUsername::parse(bad).is_err(), "{bad}");
        }
        for bad in HOSTILE {
            assert!(DeviceUsername::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn realms() {
        assert!(Realm::parse("pbx.example-1").is_ok());
        for bad in HOSTILE {
            assert!(Realm::parse(bad).is_err(), "{bad:?}");
        }
        assert!(Realm::parse("a:b").is_err());
    }

    #[test]
    fn digest_matches_a_known_value() {
        // printf 'd3f9c2a81b7e4d605:rusterisk:example' | md5
        let digest = SipDigest::new(
            &DeviceUsername::parse("d3f9c2a81b7e4d605").unwrap(),
            &Realm::parse("rusterisk").unwrap(),
            &SipPassword("example".into()),
        );
        assert_eq!(digest.expose(), "73e16f855a96b39995d8eeadee87e3e4");
        assert_eq!(SipDigest::parse(digest.expose()).unwrap(), digest);
        assert!(SipDigest::parse("MD5:abc").is_err());
    }

    #[test]
    fn generated_secrets_have_the_promised_size() {
        assert_eq!(SipPassword::generate().expose().len(), 32);
        assert_eq!(PairingCode::generate().expose().len(), 26);
        assert_eq!(DeviceToken::generate().expose().len(), 64);
    }

    #[test]
    fn secrets_do_not_print() {
        let password = SipPassword::generate();
        let token = DeviceToken::generate();
        let push = PushTarget::parse("fcm", "secret-token", "production").unwrap();
        let printed = format!("{password:?} {token:?} {push:?}");
        assert_eq!(
            printed,
            "SipPassword(hidden) DeviceToken(hidden) PushTarget(fcm, hidden)"
        );
    }

    #[test]
    fn hashes_compare() {
        assert!(SecretHash::of("a").matches(&SecretHash::of("a")));
        assert!(!SecretHash::of("a").matches(&SecretHash::of("b")));
        assert_eq!(
            SecretHash::of("abc").to_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn push_targets() {
        let apns = "ab".repeat(32);
        assert!(PushTarget::parse("apns", &apns, "sandbox").is_ok());
        assert!(PushTarget::parse("fcm", "abc:APA91b_-x", "production").is_ok());
        for (provider, token, environment, code) in [
            ("apn", apns.as_str(), "sandbox", "invalid_provider"),
            ("apns", "../../x", "sandbox", "invalid_push_token"),
            ("apns", "", "sandbox", "invalid_push_token"),
            ("fcm", "a b", "sandbox", "invalid_push_token"),
            ("fcm", "a\r\nb", "sandbox", "invalid_push_token"),
            ("fcm", "ab", "Production", "invalid_environment"),
        ] {
            let error = PushTarget::parse(provider, token, environment).unwrap_err();
            assert_eq!(error.code, code);
        }
    }
}
