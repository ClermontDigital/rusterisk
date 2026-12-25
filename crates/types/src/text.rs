//! Pieces of text with rules.

use std::{fmt, io};

use md5::{Digest, Md5};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use sha2::Sha256;
use thiserror::Error;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::{
    EMERGENCY_NUMBERS, Random,
    ids::{from_hex, write_hex},
    limits::MODEL_CHARACTERS,
};

/// Why a value was refused. The text is safe to show to whoever sent it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message}")]
pub struct Invalid {
    pub code: &'static str,
    pub message: &'static str,
}

macro_rules! read_with_parse {
    ($name:ident) => {
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                Self::parse(&text).map_err(de::Error::custom)
            }
        }
    };
}

/// A checked piece of text.
macro_rules! text_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(Box<str>);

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

        read_with_parse!($name);
    };
}

/// A value that must not reach a log. Reading it takes an explicit call to `expose`.
macro_rules! secret_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, PartialEq, Eq, Serialize)]
        #[serde(transparent)]
        pub struct $name(Box<str>);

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

        read_with_parse!($name);
    };
}

pub(crate) use {read_with_parse, text_type};

text_type! {
    /// The number people dial to reach someone in the office.
    ExtensionNumber
}

impl ExtensionNumber {
    /// For a number that is already in use. An emergency number always goes to emergency services
    /// first, whatever extensions there are.
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let valid = (2..=6).contains(&value.len())
            && value.bytes().all(|b| b.is_ascii_digit())
            && !value.starts_with('0');
        if valid {
            Ok(Self(value.into()))
        } else {
            Err(Invalid {
                code: "invalid_number",
                message: "An extension number is 2 to 6 digits and does not start with 0.",
            })
        }
    }

    /// For a number that is about to be given to someone.
    pub fn parse_new(value: &str) -> Result<Self, Invalid> {
        let number = Self::parse(value)?;
        if EMERGENCY_NUMBERS.contains(&value) {
            return Err(Invalid {
                code: "emergency_number",
                message: "This is an emergency number and cannot be an extension.",
            });
        }
        if value.len() == 6 && value.starts_with("13") {
            return Err(Invalid {
                code: "outside_number",
                message: "Numbers with six digits that start with 13 belong to businesses in \
                          Australia. Choose another one.",
            });
        }
        Ok(number)
    }
}

text_type! {
    /// The caller name shown on other phones.
    DisplayName
}

impl DisplayName {
    /// 40 letters can take 160 bytes. This keeps what phones are sent short.
    const MAX_BYTES: usize = 79;

    /// The result can differ from the input: letters typed as a base and an accent are joined, and
    /// the apostrophe that phones put in O’Brien becomes the plain one.
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let name: String = value
            .nfc()
            .map(|c| if c == '\u{2019}' { '\'' } else { c })
            .collect();
        let allowed = |c: char| {
            // Many scripts write vowels and tones as marks on the letter before.
            c.is_alphabetic()
                || is_combining_mark(c)
                || c.is_ascii_digit()
                || matches!(c, ' ' | '.' | '\'' | '-')
        };
        let valid = (1..=40).contains(&name.chars().count())
            && name.chars().all(allowed)
            && !name.starts_with(is_combining_mark)
            && !name.starts_with(' ')
            && !name.ends_with(' ');
        if !valid {
            return Err(Invalid {
                code: "invalid_name",
                message: "A name is 1 to 40 letters, digits, spaces, dots, apostrophes or hyphens, \
                          and does not start or end with a space.",
            });
        }
        if name.len() > Self::MAX_BYTES {
            return Err(Invalid {
                code: "name_too_long",
                message: "This name does not fit in the 79 bytes that phones are sent. Letters \
                          other than a to z take 2 to 4 bytes each.",
            });
        }
        Ok(Self(name.into()))
    }
}

impl From<&ExtensionNumber> for DisplayName {
    /// Digits are allowed in a name.
    fn from(number: &ExtensionNumber) -> Self {
        Self(number.0.clone())
    }
}

text_type! {
    /// The name one phone signs in with. Random, so knowing an extension says nothing about it.
    DeviceId
}

impl DeviceId {
    pub fn generate(random: &mut dyn Random) -> Self {
        let mut bytes = [0; 8];
        random.fill(&mut bytes);
        Self(format!("d{:016x}", u64::from_be_bytes(bytes)).into())
    }

    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let digits = value.strip_prefix('d').and_then(from_hex::<8>);
        if digits.is_some() {
            Ok(Self(value.into()))
        } else {
            Err(Invalid {
                code: "invalid_username",
                message: "This is not a device username.",
            })
        }
    }
}

secret_type! {
    /// A password that a phone or a trunk signs in with.
    Secret
}

impl Secret {
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let valid =
            (1..=128).contains(&value.chars().count()) && !value.chars().any(char::is_control);
        if valid {
            Ok(Self(value.into()))
        } else {
            Err(Invalid {
                code: "invalid_secret",
                message: "A password is 1 to 128 characters on one line.",
            })
        }
    }
}

/// The name of this system in every request to sign in, and so a part of every digest.
pub const REALM: &str = "rusterisk";

secret_type! {
    /// `md5(id:REALM:password)`. Enough to sign in as the device, so it is a secret too.
    SipDigest
}

impl SipDigest {
    pub fn new(id: &DeviceId, password: &Secret) -> Self {
        let digest = Md5::digest(format!("{id}:{REALM}:{}", password.expose()));
        Self(Hex(&digest).to_string().into())
    }

    pub fn parse(value: &str) -> Result<Self, Invalid> {
        if from_hex::<16>(value).is_some() {
            Ok(Self(value.into()))
        } else {
            Err(Invalid {
                code: "invalid_digest",
                message: "This is not a password digest.",
            })
        }
    }
}

struct Hex<'a>(&'a [u8]);

impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_hex(self.0, f)
    }
}

/// The SHA-256 of the key that an app opens its connection with. The key is random and long, so
/// it does not need the slow hash that a chosen password would.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyHash([u8; 32]);

impl KeyHash {
    pub fn of(key: &str) -> Self {
        Self(Sha256::digest(key).into())
    }

    pub fn parse(value: &str) -> Result<Self, Invalid> {
        from_hex(value).map(Self).ok_or(Invalid {
            code: "invalid_key_hash",
            message: "This is not the hash of a key.",
        })
    }

    pub fn to_hex(&self) -> String {
        Hex(&self.0).to_string()
    }
}

impl fmt::Debug for KeyHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeyHash(hidden)")
    }
}

impl Serialize for KeyHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&Hex(&self.0))
    }
}

read_with_parse!(KeyHash);

/// The SHA-256 of a whole file, which says whether it is the one that is meant.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileSum([u8; 32]);

impl FileSum {
    pub fn of(file: &[u8]) -> Self {
        Self(Sha256::digest(file).into())
    }

    /// The same for a file that is too long to be in memory at once.
    pub fn read(mut file: impl io::Read) -> io::Result<Self> {
        let mut sum = Sha256::new();
        let mut part = [0; 16 * 1024];
        loop {
            match file.read(&mut part) {
                Ok(0) => return Ok(Self(sum.finalize().into())),
                Ok(length) => {
                    let read = part.get(..length);
                    let too_much = || io::Error::other("more than there is room for");
                    sum.update(read.ok_or_else(too_much)?);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }

    pub fn parse(value: &str) -> Result<Self, Invalid> {
        from_hex(value).map(Self).ok_or(Invalid {
            code: "invalid_sum",
            message: "This is not the sum of a file.",
        })
    }
}

impl fmt::Display for FileSum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_hex(&self.0, f)
    }
}

impl fmt::Debug for FileSum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileSum({self})")
    }
}

impl Serialize for FileSum {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

read_with_parse!(FileSum);

/// The SHA-256 of a digest, which says whether it is the one that is meant. A password can be
/// guessed with it, so it does not print.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DigestSum([u8; 32]);

impl DigestSum {
    pub fn of(digest: &SipDigest) -> Self {
        Self(Sha256::digest(digest.expose()).into())
    }

    pub fn parse(value: &str) -> Result<Self, Invalid> {
        from_hex(value).map(Self).ok_or(Invalid {
            code: "invalid_sum",
            message: "This is not the sum of a digest.",
        })
    }
}

impl fmt::Debug for DigestSum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DigestSum(hidden)")
    }
}

impl Serialize for DigestSum {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&Hex(&self.0))
    }
}

read_with_parse!(DigestSum);

text_type! {
    /// Where a page is from, as a browser writes it in `Origin`: `https://`, a name, and a port if it
    /// is not 443.
    Origin
}

impl Origin {
    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let is_label = |label: &str| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        };
        // A browser leaves out 443, so an origin with it would never be the same as one of a page.
        let is_port = |port: &str| {
            !port.starts_with('0')
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|port| port != 443)
        };
        let is_origin = value.strip_prefix("https://").is_some_and(|rest| {
            let (name, port) = match rest.split_once(':') {
                Some((name, port)) => (name, Some(port)),
                None => (rest, None),
            };
            name.len() <= 253 && name.split('.').all(is_label) && port.is_none_or(is_port)
        });
        if is_origin {
            Ok(Self(value.into()))
        } else {
            Err(Invalid {
                code: "invalid_origin",
                message: "An origin is https:// and a name in lower case, such as \
                          https://office.example.com. A port comes after it, unless it is 443, and \
                          nothing else.",
            })
        }
    }
}

text_type! {
    /// What a phone says about itself, such as its make and its version. Anybody can write anything
    /// there, so it is only for people to read and decides nothing.
    PhoneModel
}

impl PhoneModel {
    /// Leaves out what does not print as one byte, and whatever is too long. `None`: nothing is left.
    pub fn of(text: &str) -> Option<Self> {
        // A message writes these two with a backslash in front, so they would take two bytes.
        let is_plain = |c: &char| matches!(*c, ' '..='~') && !matches!(*c, '"' | '\\');
        let text: String = text.chars().filter(is_plain).collect();
        let text: String = text.trim().chars().take(MODEL_CHARACTERS).collect();
        let text = text.trim_end();
        (!text.is_empty()).then(|| Self(text.into()))
    }

    pub fn parse(value: &str) -> Result<Self, Invalid> {
        let model = Self::of(value).filter(|model| model.as_str() == value);
        model.ok_or(Invalid {
            code: "invalid_model",
            message: "The model of a phone is 1 to 60 plain characters.",
        })
    }
}

/// Phones on a desk speak plain SIP over UDP. The app has a connection of its own and encrypts its
/// sound. So does a page in a browser, but it has no password: each of its connections is opened
/// with a ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum DeviceKind {
    Desk,
    App,
    Browser,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Repeatable;

    /// Text that means something to SIP, SQL, a shell or a terminal.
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
            let error = ExtensionNumber::parse(bad).unwrap_err();
            assert_eq!(error.code, "invalid_number", "{bad}");
        }
        for bad in HOSTILE {
            assert!(ExtensionNumber::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn numbers_that_nobody_new_can_have() {
        for number in EMERGENCY_NUMBERS {
            let error = ExtensionNumber::parse_new(number).unwrap_err();
            let code = if number.starts_with('0') {
                "invalid_number"
            } else {
                "emergency_number"
            };
            assert_eq!(error.code, code, "{number}");
        }
        for number in ["130000", "131106", "139999"] {
            let error = ExtensionNumber::parse_new(number).unwrap_err();
            assert_eq!(error.code, "outside_number", "{number}");
            // Someone who has it keeps it.
            assert!(ExtensionNumber::parse(number).is_ok());
        }
        for number in ["13", "1300", "13110", "113000", "140000"] {
            assert!(ExtensionNumber::parse_new(number).is_ok(), "{number}");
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
            "محمد",
            // These need marks.
            "नेहा",
            "সুমিতা",
            "สมหญิง",
            &longest,
        ] {
            assert_eq!(DisplayName::parse(good).unwrap().as_str(), good);
        }
        let too_long = "a".repeat(41);
        for bad in [
            " Reception",
            "Reception ",
            "a_b",
            "a/b",
            "a@b",
            "\u{308}a",
            &too_long,
        ] {
            let error = DisplayName::parse(bad).unwrap_err();
            assert_eq!(error.code, "invalid_name", "{bad:?}");
        }
        for bad in HOSTILE {
            assert!(DisplayName::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn display_names_are_tidied() {
        for (typed, kept) in [("O’Brien", "O'Brien"), ("Zoe\u{308}", "Zoë")] {
            assert_eq!(DisplayName::parse(typed).unwrap().as_str(), kept);
        }
        // 40 letters once the accents are joined to them, and 80 bytes, which is one too many.
        let error = DisplayName::parse(&"e\u{308}".repeat(40)).unwrap_err();
        assert_eq!(error.code, "name_too_long");
        assert!(error.message.contains("79 bytes"));
        let number = ExtensionNumber::parse("101").unwrap();
        assert_eq!(DisplayName::from(&number).as_str(), "101");
    }

    #[test]
    fn origins() {
        let name = [&*"a".repeat(63); 4].join(".");
        let longest = format!("https://{}:65535", &name[2..]);
        for good in [
            "https://office.example.com",
            "https://office.example.com:8443",
            "https://office",
            "https://xn--bro-hoa.example",
            "https://192.168.1.10:1",
            &longest,
        ] {
            assert_eq!(Origin::parse(good).unwrap().as_str(), good);
        }
        let too_long = format!("https://a{}", &longest["https://".len()..]);
        for bad in [
            "https://",
            "http://office.example.com",
            "HTTPS://office.example.com",
            "https://Office.example.com",
            "https://office.example.com/",
            "https://office.example.com/phone",
            "https://office.example.com?a",
            "https://office.example.com#a",
            "https://office.example.com.",
            "https://office..example.com",
            "https://-office.example.com",
            "https://office-.example.com",
            "https://office_1.example.com",
            "https://*.example.com",
            "https://anna@office.example.com",
            "https://office.example.com:",
            "https://office.example.com:0",
            "https://office.example.com:443",
            "https://office.example.com:08443",
            "https://office.example.com:+8443",
            "https://office.example.com:65536",
            "https://office.example.com:8443:1",
            "https://[::1]",
            "https://büro.example",
            "office.example.com",
            "null",
            "*",
            &too_long,
        ] {
            let error = Origin::parse(bad).unwrap_err();
            assert_eq!(error.code, "invalid_origin", "{bad}");
        }
        for bad in HOSTILE {
            assert!(Origin::parse(bad).is_err(), "{bad:?}");
            assert!(Origin::parse(&format!("https://{bad}")).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn device_ids() {
        let mut random = Repeatable::new(1);
        let first = DeviceId::generate(&mut random);
        assert_eq!(DeviceId::parse(first.as_str()).unwrap(), first);
        assert_ne!(first, DeviceId::generate(&mut random));
        for bad in [
            "d3f9c2a81b7e4d60",
            "d3f9c2a81b7e4d6055",
            "D3f9c2a81b7e4d605",
            "d3F9c2a81b7e4d605",
            "e3f9c2a81b7e4d605",
            "d+f9c2a81b7e4d605",
            "déééééééé",
        ] {
            assert!(DeviceId::parse(bad).is_err(), "{bad}");
        }
        for bad in HOSTILE {
            assert!(DeviceId::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn digest_matches_a_known_value() {
        // printf 'd3f9c2a81b7e4d605:rusterisk:example' | md5
        let digest = SipDigest::new(
            &DeviceId::parse("d3f9c2a81b7e4d605").unwrap(),
            &Secret::parse("example").unwrap(),
        );
        assert_eq!(digest.expose(), "73e16f855a96b39995d8eeadee87e3e4");
        assert_eq!(SipDigest::parse(digest.expose()).unwrap(), digest);
        assert!(SipDigest::parse("MD5:abc").is_err());
        assert!(SipDigest::parse("73E16F855A96B39995D8EEADEE87E3E4").is_err());
    }

    #[test]
    fn secrets_have_a_length_and_one_line() {
        for good in ["a", "with space", "paß;\"wörd\\", &"é".repeat(128)] {
            assert_eq!(Secret::parse(good).unwrap().expose(), good);
        }
        for bad in ["", "a\r\nb", "a\0", "a\u{85}", &"a".repeat(129)] {
            assert!(Secret::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn keys_hash_to_a_known_value() {
        let hash = KeyHash::of("abc");
        let hex = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(hash.to_hex(), hex);
        assert_eq!(KeyHash::parse(hex), Ok(hash));
        assert_ne!(hash, KeyHash::of("abd"));
        assert!(KeyHash::parse(&hex[1..]).is_err());
    }

    #[test]
    fn files_have_a_known_sum() {
        let sum = FileSum::of(b"abc");
        let hex = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(FileSum::parse(hex), Ok(sum));
        assert_ne!(sum, FileSum::of(b"abd"));
        let json = serde_json::to_string(&sum).unwrap();
        assert_eq!(json, format!("\"{hex}\""));
        assert_eq!(serde_json::from_str::<FileSum>(&json).unwrap(), sum);
        // Nobody can write one that says nothing.
        for bad in ["", &hex[1..], &hex.to_uppercase()] {
            assert!(FileSum::parse(bad).is_err(), "{bad:?}");
        }
    }

    /// Gives a file in parts of any length, and is interrupted before each of them.
    struct InParts<'a> {
        file: &'a [u8],
        next: usize,
        is_interrupted: bool,
        fails_at_the_end: bool,
    }

    impl io::Read for InParts<'_> {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            self.is_interrupted = !self.is_interrupted;
            if self.is_interrupted {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if self.file.is_empty() && self.fails_at_the_end {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.next = self.next * 7 % 20_011;
            let length = self.next.min(into.len()).min(self.file.len());
            let (part, rest) = self.file.split_at(length);
            into[..length].copy_from_slice(part);
            self.file = rest;
            Ok(length)
        }
    }

    #[test]
    fn a_file_has_the_same_sum_in_parts() {
        let file: Vec<u8> = (0..100_000_u32).map(|n| (n % 251) as u8).collect();
        let in_parts = |file, fails_at_the_end| {
            FileSum::read(InParts {
                file,
                next: 1,
                is_interrupted: false,
                fails_at_the_end,
            })
        };
        let part = 16 * 1024;
        for length in [0, 1, part - 1, part, part + 1, file.len()] {
            let file = &file[..length];
            assert_eq!(FileSum::read(file).unwrap(), FileSum::of(file), "{length}");
            assert_eq!(in_parts(file, false).unwrap(), FileSum::of(file));
            // Half of a file has no sum.
            let error = in_parts(file, true).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        }
    }

    /// Says once that it has read more than there is room for.
    struct SaysTooMuch(bool);

    impl io::Read for SaysTooMuch {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            let is_first = std::mem::take(&mut self.0);
            Ok(if is_first { into.len() + 1 } else { 0 })
        }
    }

    #[test]
    fn a_reader_that_says_too_much_gives_no_sum() {
        assert!(FileSum::read(SaysTooMuch(true)).is_err());
    }

    #[test]
    fn secrets_do_not_print() {
        let password = Secret::parse("example").unwrap();
        let digest = SipDigest::new(&DeviceId::generate(&mut Repeatable::new(1)), &password);
        let printed = format!("{password:?} {digest:?} {:?}", KeyHash::of("a"));
        assert_eq!(printed, "Secret(hidden) SipDigest(hidden) KeyHash(hidden)");
        let sum = DigestSum::of(&digest);
        assert_eq!(format!("{sum:?}"), "DigestSum(hidden)");
    }

    #[test]
    fn models_of_phones() {
        for (said, kept) in [
            (
                "Yealink SIP-T54W 96.86.0.100",
                "Yealink SIP-T54W 96.86.0.100",
            ),
            ("  Snom/D785  ", "Snom/D785"),
            ("a\r\nVia: b\0\u{1b}[31m", "aVia: b[31m"),
            ("a\"b\\c", "abc"),
            ("Zo\u{eb}\u{202e} phone", "Zo phone"),
            ("<b>'x'&", "<b>'x'&"),
        ] {
            assert_eq!(PhoneModel::of(said).unwrap().as_str(), kept);
        }
        for nothing in ["", "   ", "\u{202e}\n", "\"\\"] {
            assert_eq!(PhoneModel::of(nothing), None);
        }
        let of = |text: String| PhoneModel::of(&text).unwrap();
        let longest = "a".repeat(60);
        assert_eq!(of("a".repeat(5000)).as_str(), longest);
        // A space is no good end.
        assert_eq!(of("a".repeat(59) + " b").as_str(), "a".repeat(59));
        // What takes the most room in a message takes one byte for each character.
        let json = serde_json::to_string(&of((' '..='~').rev().collect())).unwrap();
        assert_eq!(json.len(), 62);

        assert_eq!(PhoneModel::parse(&longest).unwrap().as_str(), longest);
        for bad in ["", " a", "a ", "a\"b", "a\nb", "\u{e9}", &"a".repeat(61)] {
            assert!(PhoneModel::parse(bad).is_err(), "{bad:?}");
            assert!(serde_json::from_value::<PhoneModel>(bad.into()).is_err());
        }
    }

    #[test]
    fn json_is_plain_text_and_is_checked() {
        fn round<T>(value: &T, json: &str)
        where
            T: Serialize + de::DeserializeOwned + PartialEq + fmt::Debug,
        {
            assert_eq!(serde_json::to_string(value).unwrap(), json);
            assert_eq!(&serde_json::from_str::<T>(json).unwrap(), value);
        }
        round(&ExtensionNumber::parse("101").unwrap(), "\"101\"");
        round(&DisplayName::parse("O'Brien").unwrap(), "\"O'Brien\"");
        let id = "\"d3f9c2a81b7e4d605\"";
        round(&DeviceId::parse(id.trim_matches('"')).unwrap(), id);
        round(&Secret::parse("a b").unwrap(), "\"a b\"");
        let digest = "\"73e16f855a96b39995d8eeadee87e3e4\"";
        round(&SipDigest::parse(digest.trim_matches('"')).unwrap(), digest);
        let hash = KeyHash::of("abc");
        round(&hash, &format!("\"{}\"", hash.to_hex()));
        // Files on the disks of engines have it.
        let sum = "\"f9583f90a60a11c1c97e2cea08b9655eeed229a5aa2c5c23defc02a930b816e1\"";
        let digest = SipDigest::parse(digest.trim_matches('"')).unwrap();
        round(&DigestSum::of(&digest), sum);
        round(&DeviceKind::App, "\"App\"");
        round(&PhoneModel::of("Snom").unwrap(), "\"Snom\"");

        assert!(serde_json::from_str::<ExtensionNumber>("\"0101\"").is_err());
        assert!(serde_json::from_str::<ExtensionNumber>("101").is_err());
        assert!(serde_json::from_str::<DisplayName>("\"a_b\"").is_err());
        assert!(serde_json::from_str::<DeviceId>("\"anna\"").is_err());
        assert!(serde_json::from_str::<Secret>("\"\"").is_err());
        assert!(serde_json::from_str::<SipDigest>("\"abc\"").is_err());
        assert!(serde_json::from_str::<KeyHash>("\"abc\"").is_err());
        assert!(serde_json::from_str::<DigestSum>("\"abc\"").is_err());
    }
}
