//! Values with rules. Each type can only be built from input that follows its rule, so code that
//! holds one does not need to check it again.

use std::fmt;

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// What the engine has to know as well.
pub use ::types::{
    CallId, DatabaseId, DeviceId, DeviceKind, DisplayName, ExtensionId, ExtensionNumber, Invalid,
    KeyHash, MessageId, REALM, Secret, SipDigest,
};

use ::types::limits::RING_SECONDS;

use crate::random;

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

/// What people leave out when they dial a number nearby.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AreaCode(&'static str);

impl AreaCode {
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let codes = ["02", "03", "07", "08"];
        let known = codes.into_iter().find(|code| *code == value);
        known.map(Self).ok_or(Invalid {
            code: "invalid_area_code",
            message: "The area code is \"02\", \"03\", \"07\" or \"08\".",
        })
    }

    pub fn as_str(self) -> &'static str {
        self.0
    }
}

/// How long phones ring before a call ends, or goes somewhere else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RingSeconds(u8);

impl RingSeconds {
    pub fn parse(value: i64) -> Result<Self, Invalid> {
        let seconds = u8::try_from(value).ok();
        let valid = seconds.filter(|seconds| RING_SECONDS.contains(seconds));
        valid.map(Self).ok_or(Invalid {
            code: "invalid_seconds",
            message: "Phones ring for 5 to 120 seconds.",
        })
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

impl Default for RingSeconds {
    fn default() -> Self {
        Self(30)
    }
}

text_type! {
    /// A machine of a phone provider: a host name or an IPv4 address.
    Host
}

impl Host {
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        if link::is_host(value) {
            Ok(Self(value.to_owned()))
        } else {
            Err(Invalid {
                code: "invalid_host",
                message: "This is a name such as sip.provider.example, or an IPv4 address.",
            })
        }
    }

    /// Nobody has a name like this, or it is this machine itself.
    pub fn leads_nowhere(&self) -> bool {
        let last = self.0.rsplit('.').next().unwrap_or_default();
        let nowhere = ["invalid", "localhost", "local", "internal"];
        nowhere.iter().any(|name| last.eq_ignore_ascii_case(name))
    }

    /// Names are the same however they are written.
    pub fn is_same(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

text_type! {
    /// What a line calls itself: the name that it signs in with, or what stands in front of the @.
    LineUser
}

impl LineUser {
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        if link::is_user(value) {
            Ok(Self(value.to_owned()))
        } else {
            Err(Invalid {
                code: "invalid_user",
                message: "A user name is 1 to 128 letters, digits and signs, without spaces, quotes, \
                          backslashes or angle brackets.",
            })
        }
    }
}

mod accounts;
mod voicemail;

pub use self::{accounts::*, voicemail::*};

/// For codes that someone may have to type. It has no letters that are easily misread.
const CODE_ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

text_type! {
    /// What a phone calls itself. Shown to the admin and never given to the engine.
    DeviceName
}

/// Whether a text with this can read as something that it is not. To Unicode, line separators and
/// direction overrides are not control characters.
pub fn hides_text(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}')
}

impl DeviceName {
    pub fn parse(value: &str) -> Result<Self, Invalid> {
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

/// The username of a new phone.
pub fn new_device_id() -> DeviceId {
    DeviceId::generate(&mut random::System)
}

/// For a person who has had none here. Never one from a generator that can be repeated.
pub fn new_extension_id() -> ExtensionId {
    ExtensionId::generate(&mut random::System)
}

/// The password a phone signs in with. Shown once, then only its digest is kept.
pub fn new_password() -> Secret {
    Secret::parse(&random::alphanumeric(32)).expect("letters and digits make a password")
}

secret_type! {
    /// What an app shows when it opens its connection to the engine. 256 bits. It is shown to the
    /// app once, and only its hash is kept.
    ConnectionKey
}

impl ConnectionKey {
    pub fn generate() -> Self {
        Self(random::hex::<32>())
    }

    pub fn hash(&self) -> KeyHash {
        KeyHash::of(self.expose())
    }
}

/// As it is stored, and as the API says it.
pub fn kind_name(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Desk => "desk",
        DeviceKind::App => "mobile",
        DeviceKind::Browser => "browser",
    }
}

/// Nobody can call in a browser yet, so none is stored.
pub fn kind_named(name: &str) -> Option<DeviceKind> {
    [DeviceKind::Desk, DeviceKind::App]
        .into_iter()
        .find(|kind| kind_name(*kind) == name)
}

secret_type! {
    /// Lets one phone pair with one extension, once.
    PairingCode
}

impl PairingCode {
    /// 26 characters of 5 bits each: 130 bits.
    pub fn generate() -> Self {
        Self(random::from_alphabet(CODE_ALPHABET, 26))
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
        let token = match provider {
            // Hexadecimal, so both ways of writing it are the same token.
            "apns" => token.to_ascii_lowercase(),
            _ => token.to_owned(),
        };
        Ok(Self {
            provider,
            token,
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
    fn generated_secrets_have_the_promised_size() {
        assert_eq!(new_password().expose().len(), 32);
        assert_eq!(ConnectionKey::generate().expose().len(), 64);
        assert_eq!(PairingCode::generate().expose().len(), 26);
        assert_eq!(DeviceToken::generate().expose().len(), 64);
    }

    #[test]
    fn secrets_do_not_print() {
        let password = new_password();
        let key = ConnectionKey::generate();
        let token = DeviceToken::generate();
        let push = PushTarget::parse("fcm", "secret-token", "production").unwrap();
        let printed = format!("{password:?} {key:?} {token:?} {push:?}");
        assert_eq!(
            printed,
            "Secret(hidden) ConnectionKey(hidden) DeviceToken(hidden) PushTarget(fcm, hidden)"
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
        let google = PushTarget::parse("fcm", "abc:APA91b_-x", "production").unwrap();
        assert_eq!(google.token(), "abc:APA91b_-x");
        // One phone must not count as two because its token was written in another way.
        let small = PushTarget::parse("apns", &"0aB".repeat(30), "sandbox").unwrap();
        assert_eq!(small.token(), "0ab".repeat(30));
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
