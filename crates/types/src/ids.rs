//! Names for things that come and go.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{Random, text::Invalid};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Maker {
    Signalling,
    Exchange,
}

/// Emergency calls have room of their own everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lane {
    Emergency,
    Ordinary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    Us,
    Them,
}

/// One phone in one call. Never used twice. Signalling makes it for a call that comes in, the
/// exchange for one that goes out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LegId {
    pub maker: Maker,
    pub lane: Lane,
    pub n: u64,
}

/// One round of offer and answer. `by` began it. Each side counts its rounds of a leg from 0, and
/// 0 is the one in the first INVITE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OfferId {
    pub by: Side,
    pub n: u32,
}

/// Where a phone is. A renewal keeps it, a new address or connection gets a new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContactId(pub u64);

macro_rules! number_id {
    ($(#[$doc:meta])* $name:ident($number:ty)) => {
        $(#[$doc])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub $number);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

number_id!(TrunkId(u32));
number_id!(OfficeId(u32));
number_id!(GroupId(u32));
number_id!(ScheduleId(u32));
number_id! {
    /// Something that the server asked for. The engine says when it is done.
    RequestId(u64)
}

/// 16 random bytes, written as 32 hexadecimal digits.
macro_rules! random_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name([u8; 16]);

        impl $name {
            pub fn generate(random: &mut dyn Random) -> Self {
                let mut bytes = [0; 16];
                random.fill(&mut bytes);
                Self(bytes)
            }

            pub fn parse(text: &str) -> Result<Self, Invalid> {
                from_hex(text).map(Self).ok_or(Invalid {
                    code: "invalid_id",
                    message: "This is not an ID of 32 lower-case hexadecimal digits.",
                })
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write_hex(&self.0, f)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self)
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                Self::parse(&text).map_err(de::Error::custom)
            }
        }
    };
}

random_id! {
    /// Whoever an extension belongs to. Never given again, also not after a restore, so that nobody
    /// gets the messages and the minutes of somebody else. The folder of its messages has this name.
    ExtensionId
}
random_id! {
    /// A voicemail message, and the name of its files.
    MessageId
}
random_id! {
    /// Made with the database, so the engine notices a site from another one.
    DatabaseId
}
random_id! {
    /// Made with the volume of the engine, so the server notices a new one.
    JournalId
}
random_id! {
    /// One whole call, from the first phone to the end. The journal, the history, events and phones
    /// name it by this. `CallId` is one call to one extension, for waking its app.
    RecordId
}
random_id! {
    /// One use of a line. A call can have two of them at once.
    UseId
}

/// Names one call to an extension: a random UUID, version 4, in lower case. Whoever knows it can
/// ask about the call, so it never prints by accident.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CallId([u8; 16]);

impl CallId {
    pub fn generate(random: &mut dyn Random) -> Self {
        let mut bytes = [0; 16];
        random.fill(&mut bytes);
        // The version and the variant of RFC 9562.
        let [.., version, _, variant, _, _, _, _, _, _, _] = &mut bytes;
        *version = (*version & 0x0f) | 0x40;
        *variant = (*variant & 0x3f) | 0x80;
        Self(bytes)
    }

    pub fn parse(text: &str) -> Result<Self, Invalid> {
        let invalid = Invalid {
            code: "invalid_call_id",
            message: "This is not the ID of a call.",
        };
        let groups: Vec<&str> = text.splitn(6, '-').collect();
        let lengths = groups.iter().map(|group| group.len());
        let is_grouped = lengths.eq([8, 4, 4, 4, 12]);
        let bytes = from_hex(&groups.concat()).filter(|bytes: &[u8; 16]| {
            let [_, _, _, _, _, _, version, _, variant, ..] = bytes;
            is_grouped && version >> 4 == 4 && variant >> 6 == 0b10
        });
        bytes.map(Self).ok_or(invalid)
    }

    /// For the phone and the server. Never for a log.
    pub fn expose(&self) -> String {
        let mut text = String::with_capacity(36);
        for (place, byte) in self.0.iter().enumerate() {
            if matches!(place, 4 | 6 | 8 | 10) {
                text.push('-');
            }
            text.push_str(&format!("{byte:02x}"));
        }
        text
    }
}

impl fmt::Debug for CallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CallId(hidden)")
    }
}

impl Serialize for CallId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.expose())
    }
}

impl<'de> Deserialize<'de> for CallId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(de::Error::custom)
    }
}

pub(crate) fn write_hex(bytes: &[u8], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    bytes.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
}

/// Lower case only, so that a value has one way of being written.
pub(crate) fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    };
    if text.len() != 2 * N {
        return None;
    }
    let mut bytes = [0; N];
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
        *byte = digit(*high)? << 4 | digit(*low)?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Repeatable;

    #[test]
    fn random_ids_read_back() {
        let mut random = Repeatable::new(1);
        let first = MessageId::generate(&mut random);
        let second = MessageId::generate(&mut random);
        assert_ne!(first, second);
        assert_eq!(first.to_string().len(), 32);
        assert_eq!(MessageId::parse(&first.to_string()), Ok(first));
        assert_eq!(format!("{first:?}"), format!("MessageId({first})"));
        let json = serde_json::to_string(&first).unwrap();
        assert_eq!(serde_json::from_str::<MessageId>(&json).unwrap(), first);

        let good = "000102030405060708090a0b0c0d0eff";
        assert_eq!(DatabaseId::parse(good).unwrap().to_string(), good);
        for bad in [
            "",
            "000102030405060708090A0B0C0D0EFF",
            "000102030405060708090a0b0c0d0ef",
            "000102030405060708090a0b0c0d0eff0",
            "+00102030405060708090a0b0c0d0eff",
            "../../../../../../etc/passwd0000",
            "é00102030405060708090a0b0c0d0ef",
        ] {
            assert!(JournalId::parse(bad).is_err(), "{bad}");
            assert!(serde_json::from_value::<MessageId>(bad.into()).is_err());
        }
    }

    #[test]
    fn call_ids_are_uuids_of_version_4() {
        let mut random = Repeatable::new(2);
        for _ in 0..100 {
            let call = CallId::generate(&mut random);
            let text = call.expose();
            assert_eq!(text.len(), 36);
            assert_eq!(&text[14..15], "4", "{text}");
            assert!("89ab".contains(&text[19..20]), "{text}");
            assert_eq!(CallId::parse(&text), Ok(call));
            let json = serde_json::to_string(&call).unwrap();
            assert_eq!(json, format!("\"{text}\""));
            assert_eq!(serde_json::from_str::<CallId>(&json).unwrap(), call);
        }
        for bad in [
            "",
            "0b7e5f1c-3f5e-4c3f-9a51-6f0a1d2c3b4",
            "0b7e5f1c-3f5e-4c3f-9a51-6f0a1d2c3b4e-",
            "0b7e5f1c3-f5e-4c3f-9a51-6f0a1d2c3b4e",
            "0b7e5f1c3f5e4c3f9a516f0a1d2c3b4e",
            "0B7E5F1C-3F5E-4C3F-9A51-6F0A1D2C3B4E",
            "0b7e5f1c-3f5e-1c3f-9a51-6f0a1d2c3b4e",
            "0b7e5f1c-3f5e-4c3f-0a51-6f0a1d2c3b4e",
        ] {
            assert!(CallId::parse(bad).is_err(), "{bad}");
        }
        assert!(CallId::parse("0b7e5f1c-3f5e-4c3f-9a51-6f0a1d2c3b4e").is_ok());
    }

    #[test]
    fn call_ids_do_not_print() {
        let call = CallId::generate(&mut Repeatable::new(3));
        assert_eq!(format!("{call:?}"), "CallId(hidden)");
    }
}
