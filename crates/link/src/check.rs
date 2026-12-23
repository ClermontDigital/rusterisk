//! The rules that a whole site has to follow.

use std::{collections::HashSet, fmt::Display, hash::Hash, net::Ipv4Addr};

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use types::{DeviceKind, limits};

use crate::{Device, EmergencyRoute, Extension, FORMAT, Site, Trunk};

/// Something in a site that breaks a rule.
///
/// `row` is `site`, or what is wrong and its name: `extension 101`, `device d3f9c2a81b7e4d605`,
/// `trunk 1`. For the route to emergency services it is `emergency route 1`, counted from 1. When
/// two rows have the same thing that only one can have, this is the later one. So a site without the
/// named rows follows the rules, unless another row needs one of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Broken {
    pub row: Box<str>,
    pub rule: Box<str>,
}

/// Names every row that breaks a rule, in the order of the site.
pub fn check(site: &Site) -> Result<(), Vec<Broken>> {
    let mut check = Check::default();
    check.site(site);
    if check.broken.is_empty() {
        Ok(())
    } else {
        Err(check.broken)
    }
}

#[derive(Default)]
struct Check {
    broken: Vec<Broken>,
}

impl Check {
    fn need(&mut self, is_kept: bool, row: impl Display, rule: impl Display) {
        if !is_kept {
            self.broken.push(Broken {
                row: row.to_string().into(),
                rule: rule.to_string().into(),
            });
        }
    }

    fn site(&mut self, site: &Site) {
        self.need(
            site.format == FORMAT,
            "site",
            format_args!("The format has to be {FORMAT}."),
        );
        // Only names from the database of time zones. No path and no rule of its own.
        self.need(
            TimeZone::get(&site.zone).is_ok(),
            "site",
            "The time zone has to be a known one, such as Australia/Brisbane.",
        );
        let devices = site.extensions.iter().map(|e| e.devices.len()).sum();
        for (count, most, what) in [
            (site.extensions.len(), limits::EXTENSIONS, "extensions"),
            (devices, limits::DEVICES, "devices"),
            (site.trunks.len(), limits::TRUNKS, "trunks"),
            (site.emergency.len(), limits::TRUNKS, "emergency routes"),
        ] {
            let rule = format_args!("There can be at most {most} {what}.");
            self.need(count <= most, "site", rule);
        }
        self.extensions(&site.extensions);
        self.trunks(&site.trunks);
        self.emergency(site);
    }

    fn extensions(&mut self, extensions: &[Extension]) {
        let mut numbers = Once::default();
        let mut mailboxes = Once::default();
        let mut ids = Once::default();
        let mut keys = Once::default();
        for extension in extensions {
            let row = format_args!("extension {}", extension.number);
            self.need(
                numbers.is_new(&extension.number),
                row,
                "Each extension needs a number of its own.",
            );
            let most = limits::DEVICES_PER_EXTENSION;
            self.need(
                extension.devices.len() <= most,
                row,
                format_args!("An extension can have at most {most} devices."),
            );
            self.need(
                extension.mailbox.is_none_or(|id| mailboxes.is_new(id)),
                row,
                "Each extension needs a mailbox of its own.",
            );
            for device in &extension.devices {
                let row = format_args!("device {}", device.id);
                self.need(
                    ids.is_new(&device.id),
                    row,
                    "Each device needs an ID of its own.",
                );
                self.device(device);
                self.need(
                    device.connection_key.is_none_or(|key| keys.is_new(key)),
                    row,
                    "Each app needs a connection key of its own.",
                );
            }
        }
    }

    fn device(&mut self, device: &Device) {
        let row = format_args!("device {}", device.id);
        let has_key = device.connection_key.is_some();
        match device.kind {
            DeviceKind::App => self.need(has_key, row, "An app needs a connection key."),
            DeviceKind::Desk => {
                self.need(!has_key, row, "Only an app can have a connection key.");
                self.need(!device.can_wake, row, "Only an app can be woken.");
            }
        }
    }

    fn trunks(&mut self, trunks: &[Trunk]) {
        let mut ids = Once::default();
        for trunk in trunks {
            let row = format_args!("trunk {}", trunk.id);
            self.need(
                ids.is_new(trunk.id),
                row,
                "Each trunk needs an ID of its own.",
            );
            self.need(
                is_host(&trunk.server),
                row,
                "The server has to be a host name or an IPv4 address.",
            );
            self.need(trunk.port != Some(0), row, "The port cannot be 0.");
            let most = limits::NETWORKS_PER_TRUNK;
            self.need(
                (1..=most).contains(&trunk.networks.len()),
                row,
                format_args!("A trunk needs 1 to {most} networks of its provider."),
            );
            let least = limits::TRUNK_NETWORK_BITS;
            self.need(
                trunk.networks.iter().all(|net| {
                    let most = if net.address.is_ipv4() { 32 } else { 128 };
                    (least..=most).contains(&net.bits)
                }),
                row,
                format_args!("A network of a provider needs a length of at least /{least}."),
            );
            if let Some(sign_in) = &trunk.sign_in {
                self.need(
                    is_user(&sign_in.user),
                    row,
                    "The user name is 1 to 128 letters, digits and signs, without spaces, quotes, \
                     backslashes or angle brackets.",
                );
            }
            let most = limits::CALLS_PER_TRUNK;
            self.need(
                (1..=most).contains(&trunk.calls),
                row,
                format_args!("A trunk takes 1 to {most} calls at once."),
            );
            let area_code = trunk.area_code.as_bytes();
            self.need(
                matches!(area_code, [b'0', b'1'..=b'9']),
                row,
                "The area code is a 0 and one more digit, such as 07.",
            );
        }
    }

    fn emergency(&mut self, site: &Site) {
        let trunks: HashSet<_> = site.trunks.iter().map(|trunk| trunk.id).collect();
        let numbers: HashSet<_> = site.extensions.iter().map(|e| &e.number).collect();
        let mut used = Once::default();
        for (place, route) in (1..).zip(&site.emergency) {
            let EmergencyRoute {
                trunk,
                shows,
                callback,
            } = route;
            let row = format_args!("emergency route {place}");
            self.need(trunks.contains(trunk), row, "The trunk has to exist.");
            self.need(used.is_new(trunk), row, "Each trunk can have one route.");
            self.need(
                is_outside_number(shows),
                row,
                "The caller number is 8 to 15 digits, with or without a + in front.",
            );
            self.need(
                numbers.contains(callback),
                row,
                "The extension for calls back has to exist.",
            );
        }
    }
}

/// Notices what comes a second time.
struct Once<T>(HashSet<T>);

impl<T> Default for Once<T> {
    fn default() -> Self {
        Self(HashSet::new())
    }
}

impl<T: Eq + Hash> Once<T> {
    fn is_new(&mut self, value: T) -> bool {
        self.0.insert(value)
    }
}

fn is_host(server: &str) -> bool {
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    // A name whose last part is a number is an address with a mistake in it, such as 203.0.113.
    let is_name = || {
        server.len() <= 253
            && server.split('.').all(is_label)
            && server
                .rsplit('.')
                .next()
                .is_some_and(|last| !last.bytes().all(|b| b.is_ascii_digit()))
    };
    server.parse::<Ipv4Addr>().is_ok() || is_name()
}

/// It is put between quotes and into addresses.
fn is_user(user: &str) -> bool {
    (1..=128).contains(&user.len())
        && user
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\' | b'<' | b'>'))
}

fn is_outside_number(number: &str) -> bool {
    let digits = number.strip_prefix('+').unwrap_or(number);
    (8..=15).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests;
