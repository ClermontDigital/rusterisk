//! Which address a request came from, also behind a proxy.

use std::{net::IpAddr, str::FromStr};

use axum::http::HeaderMap;
use thiserror::Error;

const FORWARDED_FOR: &str = "x-forwarded-for";

/// An address, or a range of them such as `172.18.0.0/16`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Network {
    address: IpAddr,
    prefix: u32,
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("must be addresses such as 192.0.2.1 or 172.18.0.0/16, separated by commas")]
pub struct InvalidNetwork;

/// The proxies whose word is taken for where a request came from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustedProxies(Vec<Network>);

impl TrustedProxies {
    /// The last address in the chain that is not one of our proxies. Everything before it was
    /// written by the client, who can claim anything.
    pub fn client(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        let mut client = peer.to_canonical();
        let claims = headers.get_all(FORWARDED_FOR).iter().rev();
        let mut claims = claims.flat_map(|value| value.to_str().unwrap_or("?").rsplit(','));
        while self.contains(client) {
            // If our own proxy sent something else, it is still the nearest address we know.
            let Some(Ok(claim)) = claims.next().map(|claim| claim.trim().parse::<IpAddr>()) else {
                break;
            };
            client = claim.to_canonical();
        }
        client
    }

    /// Give this an address in its canonical form.
    pub fn contains(&self, address: IpAddr) -> bool {
        self.0.iter().any(|network| network.contains(address))
    }
}

impl FromStr for TrustedProxies {
    type Err = InvalidNetwork;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.split(',')
            .map(|one| one.trim().parse())
            .collect::<Result<_, _>>()
            .map(Self)
    }
}

impl Network {
    fn contains(&self, address: IpAddr) -> bool {
        let (bits, own_bits, length) = match (address, self.address) {
            (IpAddr::V4(a), IpAddr::V4(b)) => (a.to_bits().into(), b.to_bits().into(), 32),
            (IpAddr::V6(a), IpAddr::V6(b)) => (a.to_bits(), b.to_bits(), 128),
            _ => return false,
        };
        let different: u128 = bits ^ own_bits;
        different >> (length - self.prefix) == 0
    }
}

impl FromStr for Network {
    type Err = InvalidNetwork;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let address: IpAddr = address.parse().map_err(|_| InvalidNetwork)?;
        let longest = if address.is_ipv4() { 32 } else { 128 };
        let prefix = prefix.map_or(Ok(longest), str::parse);
        // Zero would trust everyone, and so believe anything.
        match prefix {
            Ok(prefix) if (1..=longest).contains(&prefix) => Ok(Self { address, prefix }),
            _ => Err(InvalidNetwork),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(trusted: &str, peer: &str, chain: &[&str]) -> String {
        let trusted = if trusted.is_empty() {
            TrustedProxies::default()
        } else {
            trusted.parse().unwrap()
        };
        let mut headers = HeaderMap::new();
        for value in chain {
            headers.append(FORWARDED_FOR, value.parse().unwrap());
        }
        trusted.client(peer.parse().unwrap(), &headers).to_string()
    }

    #[test]
    fn only_a_trusted_proxy_is_believed() {
        let chain = ["198.51.100.7"];
        assert_eq!(client("", "172.18.0.2", &chain), "172.18.0.2");
        assert_eq!(client("172.18.0.3", "172.18.0.2", &chain), "172.18.0.2");
        assert_eq!(client("172.18.0.2", "172.18.0.2", &chain), "198.51.100.7");
        assert_eq!(
            client("172.18.0.0/16", "::ffff:172.18.0.2", &chain),
            chain[0]
        );
        assert_eq!(client("172.18.0.0/16", "172.19.0.2", &chain), "172.19.0.2");
    }

    #[test]
    fn what_the_client_claims_is_not_believed() {
        let trusted = "172.18.0.0/16, 2001:db8::/32";
        let peer = "172.18.0.2";
        // A proxy adds the address it saw to the end, in the same header or in one more.
        for chain in [
            &["203.0.113.9, 198.51.100.7"][..],
            &["203.0.113.9", "198.51.100.7"],
            &["172.18.0.9, 198.51.100.7, 2001:db8::1"],
            &["nonsense, 198.51.100.7"],
        ] {
            assert_eq!(client(trusted, peer, chain), "198.51.100.7", "{chain:?}");
        }
    }

    #[test]
    fn without_a_usable_claim_the_proxy_itself_is_the_client() {
        for chain in [&[][..], &[""], &["unknown"], &["198.51.100.7, unknown"]] {
            assert_eq!(client("172.18.0.2", "172.18.0.2", chain), "172.18.0.2");
        }
        assert_eq!(client("10.0.0.0/8", "10.0.0.1", &["10.0.0.2"]), "10.0.0.2");
    }

    #[test]
    fn networks() {
        let contains = |network: &str, address: &str| {
            let network: Network = network.parse().unwrap();
            network.contains(address.parse().unwrap())
        };
        assert!(contains("192.0.2.128/25", "192.0.2.200"));
        assert!(!contains("192.0.2.128/25", "192.0.2.100"));
        assert!(contains("192.0.2.1", "192.0.2.1"));
        assert!(!contains("192.0.2.1", "192.0.2.2"));
        assert!(contains("2001:db8::/64", "2001:db8::ffff"));
        assert!(!contains("2001:db8::/64", "2001:db8:0:1::"));
        assert!(!contains("0.0.0.0/1", "::1"));
        for bad in [
            "",
            "proxy",
            "192.0.2.1/33",
            "192.0.2.1/0",
            "::/129",
            "1.2.3.4/-1",
            "1.2.3.4/",
        ] {
            assert_eq!(bad.parse::<Network>(), Err(InvalidNetwork), "{bad}");
        }
        assert!("192.0.2.1,".parse::<TrustedProxies>().is_err());
    }
}
