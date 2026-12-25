//! What the parts without a clock and a network are given from outside.

use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    str::FromStr,
    time::Duration,
};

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

    /// Whether every address of this one is in the other one as well.
    pub fn is_inside(&self, other: &Self) -> bool {
        self == other || (other.bits <= self.bits && other.contains(self.address))
    }

    /// Whether something in it is no other machine that anybody could mean, such as this one, or
    /// many at once. Of IPv6, everything that was never given out as well.
    pub fn has_nobody(&self) -> bool {
        let is_known = match self.address {
            IpAddr::V4(_) => true,
            // One that is an IPv4 address in fact has nothing in it, see `contains`.
            IpAddr::V6(address) => {
                let nets = PRIVATE.iter().chain([&GIVEN_OUT]);
                address.to_ipv4_mapped().is_none()
                    && nets.into_iter().any(|net| self.is_inside(net))
            }
        };
        !is_known || NOBODY.iter().any(|net| self.overlaps(net))
    }

    /// Whether none of its addresses is on the internet.
    pub fn is_private(&self) -> bool {
        let mut nets = PRIVATE.iter().chain(&NOT_ON_THE_INTERNET);
        nets.any(|net| self.is_inside(net))
    }

    /// How many of its addresses are not on the internet, also if it is much larger than that.
    pub fn private_addresses(&self) -> u128 {
        let nets = PRIVATE.iter().chain(&NOT_ON_THE_INTERNET);
        let both = nets.map(|net| match (self.is_inside(net), net.is_inside(self)) {
            (true, _) => self.size(),
            (_, true) => net.size(),
            _ => 0,
        });
        both.fold(0, u128::saturating_add)
    }

    fn size(&self) -> u128 {
        let most: u32 = if self.address.is_ipv4() { 32 } else { 128 };
        let free = most.saturating_sub(u32::from(self.bits));
        1_u128.checked_shl(free).unwrap_or(u128::MAX)
    }
}

/// Whether an address that somebody has named may be one of a private network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Private {
    Allowed,
    Refused,
    /// Somebody who looks after the site has written it down. So it can be in any network that has
    /// machines at all, whether they are on the internet or not.
    Listed,
}

// `link::check` goes by the next two lists. So if an IPv4 network in one of them changes, the format
// of a site gets a new number.

/// Private networks, for IPv4 those of RFC 1918 and for IPv6 those of RFC 4193.
const PRIVATE: [Net; 4] = [
    v4([10, 0, 0, 0], 8),
    v4([172, 16, 0, 0], 12),
    v4([192, 168, 0, 0], 16),
    v6(0xfc00, 0, 7),
];

/// Other networks whose machines are not on the internet, by IANA's lists of addresses with a
/// special use. Those for documentation are not here: nobody has them either, and tests need some.
const NOT_ON_THE_INTERNET: [Net; 3] = [
    // Between a provider of internet access and its customers. Some clouds have services there.
    v4([100, 64, 0, 0], 10),
    v4([192, 0, 0, 0], 24),
    v4([198, 18, 0, 0], 15),
];

/// What is in no way another machine that we could mean.
const NOBODY: [Net; 6] = [
    // Linux takes 0.0.0.0 for this machine.
    v4([0, 0, 0, 0], 8),
    v4([127, 0, 0, 0], 8),
    // Without a router in between. In most clouds, a machine asks 169.254.169.254 about itself.
    v4([169, 254, 0, 0], 16),
    // Many machines at once, then what was never given out, then all machines on the network.
    v4([224, 0, 0, 0], 3),
    // Two kinds with an IPv4 address inside, which could be any of those above.
    v6(0x2001, 0, 23),
    v6(0x2002, 0, 16),
];

/// All IPv6 addresses that were ever given out for single machines on the internet. So this machine
/// itself, a link, many machines at once and other ways to write an IPv4 address are not in it.
const GIVEN_OUT: Net = v6(0x2000, 0, 3);

const fn v4([a, b, c, d]: [u8; 4], bits: u8) -> Net {
    Net {
        address: IpAddr::V4(Ipv4Addr::new(a, b, c, d)),
        bits,
    }
}

const fn v6(first: u16, second: u16, bits: u8) -> Net {
    Net {
        address: IpAddr::V6(Ipv6Addr::new(first, second, 0, 0, 0, 0, 0, 0)),
        bits,
    }
}

/// Whether we may send to an address only because somebody has named it: a line in what it says
/// about its sound, or a name server. An address from where a message came does not have to go
/// through this.
///
/// Never one of `ours`, which are the addresses of this machine, and never one in `local`, the
/// networks of the phones, also if private ones are allowed.
pub fn may_be_named(address: IpAddr, ours: &[IpAddr], local: &[Net], private: Private) -> bool {
    let address = address.to_canonical();
    let is_in = |nets: &[Net]| nets.iter().any(|net| net.contains(address));
    if is_in(local) || ours.iter().any(|ours| ours.to_canonical() == address) {
        return false;
    }
    if is_in(&PRIVATE) {
        return private != Private::Refused;
    }
    if is_in(&NOT_ON_THE_INTERNET) {
        return private == Private::Listed;
    }
    !is_in(&NOBODY) && (address.is_ipv4() || GIVEN_OUT.contains(address))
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
    fn a_network_that_is_inside_another_one() {
        for (one, other, is_inside) in [
            ("192.168.1.0/24", "192.168.1.0/24", true),
            ("192.168.1.77/24", "192.168.1.0/24", true),
            ("192.168.1.0/24", "192.168.0.0/23", true),
            ("192.168.1.0/24", "192.168.1.0/25", false),
            ("192.168.1.0/24", "192.168.2.0/24", false),
            ("192.168.1.0/24", "0.0.0.0/0", true),
            ("2001:db8:1::/48", "2001:db8::/32", true),
            ("2001:db8::/32", "2001:db8:1::/48", false),
            ("192.168.1.0/24", "::/0", false),
            // Nobody writes one like this, but it is the same as before.
            ("::ffff:192.168.1.0/120", "::ffff:192.168.1.0/120", true),
        ] {
            assert_eq!(net(one).is_inside(&net(other)), is_inside, "{one} {other}");
        }
    }

    #[test]
    fn what_a_network_of_a_provider_should_not_have() {
        for (network, has_nobody, private) in [
            ("203.0.113.0/24", false, 0),
            ("8.8.8.8", false, 0),
            ("2404:6800::/32", false, 0),
            // Private ones, whole or as a part of a larger one.
            ("192.168.1.0/24", false, 256),
            ("10.1.2.3", false, 1),
            ("10.0.0.0/8", false, 1 << 24),
            ("192.0.0.0/8", false, (1 << 16) + (1 << 8)),
            ("172.0.0.0/8", false, 1 << 20),
            ("100.64.0.9", false, 1),
            ("fd00::1", false, 1),
            ("fc00::/7", false, 1 << 121),
            // This machine, one without a router in between, many at once, all of them.
            ("127.0.0.1", true, 0),
            ("126.0.0.0/7", true, 0),
            ("169.254.169.254", true, 0),
            ("169.0.0.0/8", true, 0),
            ("0.0.0.0/8", true, 0),
            ("239.1.1.1", true, 0),
            ("255.255.255.255", true, 0),
            ("::1", true, 0),
            ("fe80::1", true, 0),
            ("ff02::1", true, 0),
            ("2002:7f00:1::/48", true, 0),
            ("2000::/3", true, 0),
            // Never anybody's address, because it is an IPv4 one.
            ("::ffff:203.0.113.7", true, 0),
        ] {
            let it = net(network);
            assert_eq!(it.has_nobody(), has_nobody, "{network}");
            assert_eq!(it.private_addresses(), private, "{network}");
        }
        let everything = net("0.0.0.0/0");
        assert!(everything.has_nobody());
        let all = (1 << 24) + (1 << 20) + (1 << 16) + (1 << 22) + (1 << 8) + (1 << 17);
        assert_eq!(everything.private_addresses(), all);
        // As large as they get. Nothing overflows.
        assert!(net("::/0").private_addresses() >= 1 << 121);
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

    fn named(address: &str, private: Private) -> bool {
        may_be_named(address.parse().unwrap(), &[], &[], private)
    }

    /// Of each network the first address, the last one, and those beside it.
    #[test]
    fn an_address_that_is_not_on_the_internet_is_never_named() {
        for (first, last, before, after) in [
            ("0.0.0.0", "0.255.255.255", None, Some("1.0.0.0")),
            (
                "100.64.0.0",
                "100.127.255.255",
                Some("100.63.255.255"),
                Some("100.128.0.0"),
            ),
            (
                "127.0.0.0",
                "127.255.255.255",
                Some("126.255.255.255"),
                Some("128.0.0.0"),
            ),
            (
                "169.254.0.0",
                "169.254.255.255",
                Some("169.253.255.255"),
                Some("169.255.0.0"),
            ),
            (
                "192.0.0.0",
                "192.0.0.255",
                Some("191.255.255.255"),
                Some("192.0.1.0"),
            ),
            (
                "198.18.0.0",
                "198.19.255.255",
                Some("198.17.255.255"),
                Some("198.20.0.0"),
            ),
            (
                "224.0.0.0",
                "255.255.255.255",
                Some("223.255.255.255"),
                None,
            ),
        ] {
            for private in [Private::Allowed, Private::Refused] {
                for never in [first, last] {
                    assert!(!named(never, private), "{never}");
                    assert!(!named(&format!("::ffff:{never}"), private), "{never}");
                    // The older way to write it, which counts as no IPv4 address.
                    assert!(!named(&format!("::{never}"), private), "{never}");
                }
                for other in before.into_iter().chain(after) {
                    assert!(named(other, private), "{other}");
                    assert!(named(&format!("::ffff:{other}"), private), "{other}");
                }
            }
        }
        // One of each kind by its own name.
        for never in [
            "127.0.0.1",
            "169.254.169.254",
            "239.1.2.3",
            "240.0.0.1",
            "::",
            "::1",
            "64:ff9b::7f00:1",
            "100::1",
            "1fff:ffff::1",
            "2001::1",
            "2001:1ff:ffff::1",
            "2002:7f00:1::1",
            "4000::",
            "fbff:ffff::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
        ] {
            assert!(!named(never, Private::Allowed), "{never}");
        }
        for good in [
            "192.0.2.1",
            "198.51.100.7",
            "203.0.113.9",
            "2000::1",
            "2001:200::1",
            "2001:db8::1",
            "2003::1",
            "3fff:ffff::1",
        ] {
            assert!(named(good, Private::Refused), "{good}");
        }
    }

    #[test]
    fn a_private_address_is_named_only_where_that_is_allowed() {
        for (first, last, before, after) in [
            ("10.0.0.0", "10.255.255.255", "9.255.255.255", "11.0.0.0"),
            (
                "172.16.0.0",
                "172.31.255.255",
                "172.15.255.255",
                "172.32.0.0",
            ),
            (
                "192.168.0.0",
                "192.168.255.255",
                "192.167.255.255",
                "192.169.0.0",
            ),
        ] {
            for address in [first, last] {
                for address in [address.into(), format!("::ffff:{address}")] {
                    assert!(named(&address, Private::Allowed), "{address}");
                    assert!(!named(&address, Private::Refused), "{address}");
                }
            }
            for address in [before, after] {
                assert!(named(address, Private::Refused), "{address}");
            }
        }
        for address in ["fc00::", "fdff:ffff::1"] {
            assert!(named(address, Private::Allowed), "{address}");
            assert!(!named(address, Private::Refused), "{address}");
        }
    }

    #[test]
    fn an_address_from_a_list_can_be_in_every_network_that_has_machines() {
        for good in [
            "10.1.2.3",
            "172.16.1.2",
            "192.168.1.77",
            "::ffff:192.168.1.77",
            "100.64.0.0",
            "100.127.255.255",
            "192.0.0.1",
            "198.18.0.0",
            "198.19.255.255",
            "203.0.113.9",
            "fd00::1",
            "2001:db8::1",
        ] {
            assert!(named(good, Private::Listed), "{good}");
        }
        for never in [
            "0.0.0.0",
            "0.1.2.3",
            "127.0.0.1",
            "127.255.255.255",
            "::ffff:127.0.0.1",
            "169.254.0.0",
            "169.254.169.254",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::7f00:1",
            "64:ff9b::7f00:1",
            "2001::1",
            "2002:7f00:1::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!named(never, Private::Listed), "{never}");
        }
        let ours: IpAddr = "192.168.1.2".parse().unwrap();
        assert!(!may_be_named(ours, &[ours], &[], Private::Listed));
    }

    #[test]
    fn nobody_names_this_machine_or_a_network_of_phones() {
        let ours: [IpAddr; 2] = ["192.168.1.2", "203.0.113.2"].map(|it| it.parse().unwrap());
        let local = [net("192.168.1.0/24"), net("198.51.100.0/24")];
        let named = |address: &str, ours: &[IpAddr], local: &[Net]| {
            may_be_named(address.parse().unwrap(), ours, local, Private::Allowed)
        };
        for address in ["192.168.1.2", "203.0.113.2", "::ffff:203.0.113.2"] {
            assert!(named(address, &[], &[]), "{address}");
            assert!(!named(address, &ours, &[]), "{address}");
        }
        for address in ["192.168.1.77", "198.51.100.7", "::ffff:198.51.100.7"] {
            assert!(named(address, &ours, &[]), "{address}");
            assert!(!named(address, &ours, &local), "{address}");
        }
        // The next one to each of them.
        for address in ["203.0.113.3", "192.168.2.2", "198.51.101.1"] {
            assert!(named(address, &ours, &local), "{address}");
        }
        // However ours is written.
        let mapped: [IpAddr; 1] = ["::ffff:203.0.113.2".parse().unwrap()];
        assert!(!named("203.0.113.2", &mapped, &[]));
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
