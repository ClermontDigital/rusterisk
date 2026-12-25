//! What the parts without a clock and a network are given from outside.

use std::{fmt, net::IpAddr, str::FromStr, time::Duration};

use jiff::Timestamp;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{limits::SDP_BYTES, text::Invalid};

/// The moment something happens. Everything that waits counts from `since_start`, because the
/// clock on the wall can be set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    pub since_start: Duration,
    pub wall: Timestamp,
}

/// Where randomness comes from. The same every time in tests.
pub trait Random: Send {
    fn fill(&mut self, bytes: &mut [u8]);
}

/// The same bytes for the same seed. Everyone can guess them, so this is for tests only.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Clone)]
pub struct Repeatable(u64);

#[cfg(any(test, feature = "testing"))]
impl Repeatable {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }
}

#[cfg(any(test, feature = "testing"))]
impl Random for Repeatable {
    fn fill(&mut self, bytes: &mut [u8]) {
        for chunk in bytes.chunks_mut(8) {
            // SplitMix64, which is in the public domain.
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut n = self.0;
            n = (n ^ (n >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            n = (n ^ (n >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            n ^= n >> 31;
            for (byte, value) in chunk.iter_mut().zip(n.to_le_bytes()) {
                *byte = value;
            }
        }
    }
}

/// A range of addresses, such as `192.168.0.0/16`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Net {
    pub address: IpAddr,
    pub bits: u8,
}

impl Net {
    /// An IPv4 address counts as what it is, also when it is written as an IPv6 one.
    pub fn contains(&self, address: IpAddr) -> bool {
        let bits = u32::from(self.bits);
        match (self.address.to_canonical(), address.to_canonical()) {
            (IpAddr::V4(net), IpAddr::V4(address)) => {
                bits <= 32 && {
                    let differs = net.to_bits() ^ address.to_bits();
                    differs.leading_zeros() >= bits
                }
            }
            (IpAddr::V6(net), IpAddr::V6(address)) => {
                bits <= 128 && {
                    let differs = net.to_bits() ^ address.to_bits();
                    differs.leading_zeros() >= bits
                }
            }
            _ => false,
        }
    }

    /// Whether any address is in both.
    pub fn overlaps(&self, other: &Self) -> bool {
        // The larger one of the two contains the beginning of the other one.
        self.contains(other.address) || other.contains(self.address)
    }
}

impl FromStr for Net {
    type Err = Invalid;

    /// An address without a length is a network of one.
    fn from_str(text: &str) -> Result<Self, Invalid> {
        let invalid = Invalid {
            code: "invalid_network",
            message: "A network looks like 192.168.1.0/24.",
        };
        let (address, bits) = match text.split_once('/') {
            Some((address, bits)) => (address, Some(bits)),
            None => (text, None),
        };
        let address: IpAddr = address.parse().map_err(|_| invalid.clone())?;
        let most = if address.is_ipv4() { 32 } else { 128 };
        let bits = match bits {
            None => most,
            Some(bits) if (1..=3).contains(&bits.len()) => {
                let is_number = bits.bytes().all(|b| b.is_ascii_digit());
                let bits = bits.parse().ok().filter(|bits| *bits <= most && is_number);
                bits.ok_or(invalid)?
            }
            Some(_) => return Err(invalid),
        };
        Ok(Self { address, bits })
    }
}

impl fmt::Display for Net {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.address, self.bits)
    }
}

impl Serialize for Net {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Net {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(de::Error::custom)
    }
}

/// From where somebody talks to us, and by which way. An address is only as good as that way: on a
/// local network it says in which office somebody is. Whoever comes through the front can be
/// anywhere, so there it says nothing, also if it looks like one of an office. It is for showing
/// and for counting then, and `Site::office_at` finds no office for it.
///
/// So nothing makes one of these from an address alone:
///
/// ```
/// fn whence(address: std::net::IpAddr) -> types::Where {
///     types::Where::Front(address)
/// }
/// ```
///
/// ```compile_fail,E0277
/// fn whence(address: std::net::IpAddr) -> types::Where {
///     address.into()
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "Written", into = "Written")]
pub enum Where {
    /// Over UDP, to a socket of the engine.
    Direct(IpAddr),
    /// Over TLS, through the front, which says the address.
    Front(IpAddr),
}

impl Where {
    /// For showing and counting. Whoever looks for an office needs all of it.
    pub fn ip(self) -> IpAddr {
        match self {
            Self::Direct(address) | Self::Front(address) => address,
        }
    }

    /// Whether what goes this way is encrypted.
    pub fn is_encrypted(self) -> bool {
        matches!(self, Self::Front(_))
    }

    /// An IPv4 address as what it is, also when it is written as an IPv6 one.
    pub fn to_canonical(self) -> Self {
        match self {
            Self::Direct(address) => Self::Direct(address.to_canonical()),
            Self::Front(address) => Self::Front(address.to_canonical()),
        }
    }
}

/// A `Where` as it stands in messages, in the journal and on the disk, with `serde(flatten)` in
/// whatever has it. At first there was only the address.
#[derive(Serialize, Deserialize)]
#[serde(rename = "Where")]
struct Written {
    address: IpAddr,
    #[serde(default)]
    encrypted: bool,
}

impl From<Written> for Where {
    fn from(written: Written) -> Self {
        match written.encrypted {
            true => Self::Front(written.address),
            false => Self::Direct(written.address),
        }
    }
}

impl From<Where> for Written {
    fn from(place: Where) -> Self {
        Self {
            address: place.ip(),
            encrypted: place.is_encrypted(),
        }
    }
}

/// What a phone says about its sound. Nobody but `crates/sound` looks into it.
#[derive(Clone, PartialEq, Eq)]
pub struct Sdp(Box<str>);

impl Sdp {
    /// `None` if it is too large.
    pub fn new(text: impl Into<Box<str>>) -> Option<Self> {
        let text = text.into();
        (text.len() <= SDP_BYTES).then_some(Self(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Sdp {
    /// It has addresses and passwords in it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sdp({} bytes)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(text: &str) -> Net {
        text.parse().unwrap()
    }

    fn contains(network: &str, address: &str) -> bool {
        net(network).contains(address.parse().unwrap())
    }

    #[test]
    fn where_somebody_is_stands_beside_other_things_and_the_older_form_is_direct() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Around {
            before: u8,
            #[serde(flatten)]
            address: Where,
            after: u8,
        }
        let around = |address| Around {
            before: 1,
            address,
            after: 2,
        };
        let address = "192.168.1.20".parse().unwrap();
        let read = |json: &str| serde_json::from_str::<Around>(json);
        for (place, encrypted) in [
            (Where::Direct(address), "false"),
            (Where::Front(address), "true"),
        ] {
            let json = format!(
                r#"{{"before":1,"address":"192.168.1.20","encrypted":{encrypted},"after":2}}"#
            );
            assert_eq!(serde_json::to_string(&around(place)).unwrap(), json);
            assert_eq!(read(&json).unwrap(), around(place));
        }
        let older = r#"{"before":1,"address":"192.168.1.20","after":2,"later":[1]}"#;
        assert_eq!(read(older).unwrap(), around(Where::Direct(address)));
        for wrong in [
            r#"{"before":1,"encrypted":true,"after":2}"#,
            r#"{"before":1,"address":"192.168.1.20","encrypted":null,"after":2}"#,
            r#"{"before":1,"address":"192.168.1.20","encrypted":1,"after":2}"#,
            r#"{"before":1,"address":"office","encrypted":false,"after":2}"#,
        ] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_same_address_by_two_ways_is_not_the_same_place() {
        let [address, mapped] =
            ["192.168.1.20", "::ffff:192.168.1.20"].map(|it| it.parse().unwrap());
        let (direct, front) = (Where::Direct(address), Where::Front(address));
        assert_ne!(direct, front);
        assert_eq!(direct.ip(), front.ip());
        assert!(front.is_encrypted() && !direct.is_encrypted());
        assert_eq!(Where::Direct(mapped).to_canonical(), direct);
        assert_eq!(Where::Front(mapped).to_canonical(), front);
    }

    #[test]
    fn networks() {
        assert!(contains("192.168.1.0/24", "192.168.1.255"));
        assert!(!contains("192.168.1.0/24", "192.168.2.0"));
        assert!(contains("172.16.0.0/12", "172.31.255.255"));
        assert!(!contains("172.16.0.0/12", "172.32.0.0"));
        // What is beyond the length does not matter.
        assert!(contains("192.168.1.77/24", "192.168.1.1"));
        assert!(contains("203.0.113.10", "203.0.113.10"));
        assert!(!contains("203.0.113.10", "203.0.113.11"));
        assert!(contains("0.0.0.0/0", "8.8.8.8"));
        assert!(!contains("0.0.0.0/0", "::1"));
        assert!(contains("2001:db8::/32", "2001:db8:ffff::1"));
        assert!(!contains("2001:db8::/32", "2001:db9::1"));
        assert!(!contains("::/0", "192.168.1.1"));
        assert!(contains("192.168.1.0/24", "::ffff:192.168.1.5"));
    }

    #[test]
    fn networks_with_an_address_in_common() {
        for (one, other, is_both) in [
            ("192.168.1.0/24", "192.168.1.0/24", true),
            ("192.168.0.0/16", "192.168.1.0/24", true),
            ("192.168.1.128/25", "192.168.1.0/24", true),
            ("192.168.1.0/25", "192.168.1.128/25", false),
            ("192.168.1.0/24", "192.168.2.0/24", false),
            ("192.168.1.77", "192.168.1.0/24", true),
            ("2001:db8::/32", "2001:db8:1::/48", true),
            ("::/0", "192.168.1.0/24", false),
        ] {
            assert_eq!(net(one).overlaps(&net(other)), is_both, "{one} {other}");
            assert_eq!(net(other).overlaps(&net(one)), is_both, "{other} {one}");
        }
    }

    #[test]
    fn a_length_that_cannot_be_contains_nothing() {
        for bits in [33, 128, 255] {
            let address = "192.168.1.1".parse().unwrap();
            assert!(!Net { address, bits }.contains(address));
        }
        let address = "::1".parse().unwrap();
        let bits = 129;
        assert!(!Net { address, bits }.contains(address));
    }

    #[test]
    fn networks_read_back() {
        for text in ["192.168.1.0/24", "0.0.0.0/0", "2001:db8::/32", "::1/128"] {
            assert_eq!(net(text).to_string(), text);
            let json = serde_json::to_string(&net(text)).unwrap();
            assert_eq!(json, format!("\"{text}\""));
            assert_eq!(serde_json::from_str::<Net>(&json).unwrap(), net(text));
        }
        assert_eq!(net("203.0.113.10").to_string(), "203.0.113.10/32");
        for bad in [
            "",
            "/",
            "192.168.1.0/",
            "192.168.1.0/33",
            "192.168.1.0/-1",
            "192.168.1.0/+8",
            "192.168.1.0/ 8",
            "192.168.1.0/0024",
            "192.168.1/24",
            "192.168.1.0/24/24",
            "::1/129",
            "example.com",
            "example.com/24",
        ] {
            assert!(bad.parse::<Net>().is_err(), "{bad}");
        }
    }

    #[test]
    fn descriptions_of_sound_have_a_largest_size_and_do_not_print() {
        let sdp = Sdp::new("a".repeat(SDP_BYTES)).unwrap();
        assert_eq!(format!("{sdp:?}"), "Sdp(16384 bytes)");
        assert_eq!(Sdp::new("a".repeat(SDP_BYTES + 1)), None);
    }

    #[test]
    fn repeatable_randomness() {
        let take = |seed| {
            let (mut random, mut bytes) = (Repeatable::new(seed), [0; 20]);
            random.fill(&mut bytes);
            bytes
        };
        assert_eq!(take(1), take(1));
        assert_ne!(take(1), take(2));
        assert!(take(1).iter().filter(|byte| **byte == 0).count() < 4);
    }
}
