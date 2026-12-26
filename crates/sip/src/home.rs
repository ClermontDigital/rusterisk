//! Where each desk phone is at home: the address where it has signed in first. What a device may do
//! at emergency services is counted once for its home and once for all other addresses together.
//!
//! The same address over TLS and without it are two. Nothing else goes by it. A phone rings where it
//! is signed in now.

use std::{collections::BTreeMap, time::Duration};

use types::{DeviceId, SipDigest, Where, limits};

use crate::places::Places;

/// What is kept for a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Home {
    pub device: DeviceId,
    pub address: Where,
    /// For how long the device has not signed in from there while we were running. If other time
    /// counted as well, an office that was closed for weeks would begin without any home.
    pub missing: Duration,
}

#[derive(Debug)]
struct Known {
    address: Where,
    /// How long the device was missing there at `since`.
    missing: Duration,
    since: Duration,
    /// The other address where it is signed in, and since when. Not kept, so an hour begins anew
    /// with each start.
    other: Option<(Where, Duration)>,
    /// A new password ends the home. `None` as long as no site has said it.
    digest: Option<SipDigest>,
    /// Ends with the home, so also with a new password. Not kept.
    places: Places,
}

impl Known {
    fn missing(&self, now: Duration) -> Duration {
        self.missing.saturating_add(now.saturating_sub(self.since))
    }
}

/// Only of desk phones.
#[derive(Debug, Default)]
pub struct Homes(BTreeMap<DeviceId, Known>);

impl Homes {
    pub fn is_at_home(&self, device: &DeviceId, address: Where) -> bool {
        let home = self.0.get(device);
        home.is_some_and(|home| home.address == address.to_canonical())
    }

    /// This device has signed a `REGISTER` at this address. `is_here`: it is signed in there now.
    /// Gives whether its home has moved there.
    pub fn signed(
        &mut self,
        now: Duration,
        device: &DeviceId,
        digest: &SipDigest,
        address: Where,
        is_here: bool,
    ) -> bool {
        let address = address.to_canonical();
        let Some(home) = self.0.get_mut(device) else {
            if is_here {
                self.begin(now, device, Some(digest), address);
            }
            return false;
        };
        if home.address == address {
            (home.missing, home.since, home.other) = (Duration::ZERO, now, None);
            return false;
        }
        let known = home.other.filter(|(other, _)| *other == address);
        home.other = is_here.then(|| known.unwrap_or((address, now)));
        let has_stayed = |(_, since)| now.saturating_sub(since) >= limits::HOME_STAYS;
        let moves = home.missing(now) >= limits::HOME_MISSING && home.other.is_some_and(has_stayed);
        if moves {
            self.begin(now, device, Some(digest), address);
        }
        moves
    }

    /// The device has signed a request at this address: a sign-in with this Call-ID and this
    /// number, or a call.
    pub fn saw(
        &mut self,
        now: Duration,
        device: &DeviceId,
        address: Where,
        sign_in: Option<(&str, u32)>,
    ) {
        if let Some(home) = self.0.get_mut(device) {
            let address = address.to_canonical();
            home.places.signed(now, home.address, address, sign_in);
        }
    }

    /// A `REGISTER` in the name of this device has got a challenge.
    pub fn asked(&mut self, device: &DeviceId, address: Where, call_id: &str, cseq: u32) {
        if let Some(home) = self.0.get_mut(device) {
            home.places.asked(address.to_canonical(), call_id, cseq);
        }
    }

    /// Where another phone signs in as this device, which is at `address`, and when that was seen
    /// last.
    pub fn second_place(
        &self,
        now: Duration,
        device: &DeviceId,
        address: Where,
    ) -> Option<(Duration, Where)> {
        self.0.get(device)?.places.second(now, address)
    }

    /// It is signed out, wherever it was.
    pub fn signed_out(&mut self, device: &DeviceId) {
        if let Some(home) = self.0.get_mut(device) {
            home.other = None;
        }
    }

    /// `phone` gives the digest of a desk phone. Only a site that comes from the server can end a
    /// home. One from the disk may lack a phone that comes back with the next site.
    pub fn set_site<'a>(
        &mut self,
        is_from_server: bool,
        phone: impl Fn(&DeviceId) -> Option<&'a SipDigest>,
    ) {
        self.0.retain(|device, home| {
            let digest = phone(device);
            let is_new = home.digest.is_some() && home.digest.as_ref() != digest;
            if is_from_server && (digest.is_none() || is_new) {
                return false;
            }
            if home.digest.is_none() {
                home.digest = digest.cloned();
            }
            true
        });
    }

    pub fn to_keep(&self, now: Duration) -> Vec<Home> {
        let to_keep = |(device, home): (&DeviceId, &Known)| Home {
            device: device.clone(),
            address: home.address,
            missing: home.missing(now),
        };
        self.0.iter().map(to_keep).collect()
    }

    /// What was kept is the home, however late it comes and wherever the device has signed in since
    /// the start.
    pub fn restore(&mut self, now: Duration, kept: Home, digest: Option<&SipDigest>) {
        let address = kept.address.to_canonical();
        let known = self.0.get(&kept.device);
        if known.is_some_and(|known| known.address == address) {
            // It has been there since the start, so nothing is missing any more.
            return;
        }
        self.begin(now, &kept.device, digest, address);
        if let Some(home) = self.0.get_mut(&kept.device) {
            home.missing = kept.missing;
        }
    }

    /// The device was signed in there when we stopped. That is a home for one that has none.
    pub fn was_signed_in(
        &mut self,
        now: Duration,
        device: &DeviceId,
        digest: &SipDigest,
        address: Where,
    ) {
        if !self.0.contains_key(device) {
            self.begin(now, device, Some(digest), address.to_canonical());
        }
    }

    fn begin(
        &mut self,
        now: Duration,
        device: &DeviceId,
        digest: Option<&SipDigest>,
        address: Where,
    ) {
        if self.0.len() >= limits::PHONES_SIGNED_IN && !self.0.contains_key(device) {
            return;
        }
        let known = self.0.remove(device);
        let home = Known {
            address,
            missing: Duration::ZERO,
            since: now,
            other: None,
            digest: digest.cloned(),
            places: known.map(|known| known.places).unwrap_or_default(),
        };
        self.0.insert(device.clone(), home);
    }
}

#[cfg(test)]
mod tests {
    use types::Secret;

    use super::*;

    const HERE: &str = "192.168.1.12";
    const THERE: &str = "192.168.1.99";
    const FURTHER: &str = "192.168.1.98";
    const HOUR: u64 = 60 * 60;
    const DAY: u64 = 24 * HOUR;

    fn direct(at: &str) -> Where {
        Where::Direct(at.parse().unwrap())
    }

    fn ben() -> DeviceId {
        DeviceId::parse("d00000000000000b2").unwrap()
    }

    fn digest(password: &str) -> SipDigest {
        SipDigest::new(&ben(), &Secret::parse(password).unwrap())
    }

    /// One phone and its home, with a time in seconds.
    #[derive(Default)]
    struct World {
        homes: Homes,
        now: u64,
    }

    impl World {
        /// With a home that this phone has just come to.
        fn new() -> Self {
            let mut world = Self::default();
            world.signs_in(HERE);
            assert!(world.is_home(HERE));
            world
        }

        fn signed(&mut self, at: &str, is_here: bool) -> bool {
            let (now, at) = (Duration::from_secs(self.now), direct(at));
            let digest = digest("ben's");
            self.homes.signed(now, &ben(), &digest, at, is_here)
        }

        fn signs_in(&mut self, at: &str) {
            self.signed(at, true);
        }

        /// Signs in there every five minutes for so long, and once more at the end.
        fn stays(&mut self, at: &str, seconds: u64) {
            let end = self.now + seconds;
            while self.now < end {
                self.signs_in(at);
                self.now = end.min(self.now + 300);
            }
            self.signs_in(at);
        }

        fn is_home(&self, at: &str) -> bool {
            self.homes.is_at_home(&ben(), direct(at))
        }

        /// Another start, some time later.
        fn restarts(&mut self) {
            let kept = self.homes.to_keep(Duration::from_secs(self.now));
            *self = Self::default();
            for home in kept {
                self.homes.restore(Duration::ZERO, home, None);
            }
        }
    }

    #[test]
    fn a_home_is_the_address_of_the_first_sign_in() {
        let mut world = World::default();
        assert!(!world.is_home(HERE));
        // Whoever only signs out is nowhere.
        world.signed(THERE, false);
        assert!(!world.is_home(THERE));
        world.signs_in(HERE);
        world.stays(THERE, 29 * DAY);
        assert!(world.is_home(HERE) && !world.is_home(THERE));
        // It was away for so long, and is at home again at once.
        world.signs_in(HERE);
        world.stays(THERE, 29 * DAY);
        assert!(world.is_home(HERE) && !world.is_home(THERE));
    }

    #[test]
    fn a_home_moves_after_30_days_to_where_the_device_stays() {
        let mut world = World::new();
        world.now = 30 * DAY - 1;
        world.stays(THERE, HOUR - 1);
        assert!(world.is_home(HERE));
        world.now += 1;
        assert!(world.signed(THERE, true));
        assert!(world.is_home(THERE) && !world.is_home(HERE));
        // And there it counts from the start.
        world.stays(HERE, 30 * DAY - 1);
        assert!(world.is_home(THERE));
    }

    #[test]
    fn a_home_that_moves_or_comes_late_changes_nothing_about_a_second_place() {
        for moves in [true, false] {
            let mut world = World::new();
            world.now = 30 * DAY;
            for (how, cseq) in [("", 1), ("::ffff:", 2)] {
                for (at, call_id) in [(FURTHER, "a"), (THERE, "b")] {
                    let at = format!("{how}{at}");
                    world.signs_in(&at);
                    let now = Duration::from_secs(world.now);
                    let (at, sign_in) = (direct(&at), Some((call_id, cseq)));
                    world.homes.saw(now, &ben(), at, sign_in);
                }
            }
            if moves {
                world.stays(THERE, HOUR);
            } else {
                let kept = Home {
                    device: ben(),
                    address: direct(THERE),
                    missing: Duration::ZERO,
                };
                let now = Duration::from_secs(world.now);
                world.homes.restore(now, kept, None);
            }
            assert!(world.is_home(THERE));
            let now = Duration::from_secs(world.now);
            let second = world.homes.second_place(now, &ben(), direct(THERE));
            let second = second.map(|(_, at)| at);
            assert_eq!(second, Some(direct(FURTHER)), "{moves}");
        }
    }

    #[test]
    fn the_hour_may_lie_inside_the_30_days() {
        let mut world = World::new();
        world.stays(THERE, 30 * DAY - 1);
        assert!(world.is_home(HERE));
        world.now += 1;
        assert!(world.signed(THERE, true));
        assert!(world.is_home(THERE));
    }

    #[test]
    fn a_home_stays_while_the_device_is_nowhere_for_an_hour() {
        // At two other addresses in turn, or signed out in between, by itself or by us.
        for how in 0..3 {
            let mut world = World::new();
            while world.now < 60 * DAY {
                world.stays(THERE, HOUR - 1);
                match how {
                    0 => world.signs_in(FURTHER),
                    1 => _ = world.signed(THERE, false),
                    _ => world.homes.signed_out(&ben()),
                }
            }
            assert!(world.is_home(HERE), "{how}");
            world.stays(THERE, HOUR);
            assert!(world.is_home(THERE), "{how}");
        }
    }

    #[test]
    fn a_home_outlives_a_restart() {
        let mut world = World::new();
        world.homes.signed_out(&ben());
        world.restarts();
        assert!(world.is_home(HERE));
        // The time goes on where it was, and only while we run. The hour begins anew.
        world.stays(THERE, 20 * DAY);
        world.restarts();
        world.stays(THERE, 10 * DAY - 1);
        assert!(world.is_home(HERE));
        world.restarts();
        world.now = 1;
        world.stays(THERE, HOUR - 1);
        assert!(world.is_home(HERE));
        world.now += 1;
        world.signs_in(THERE);
        assert!(world.is_home(THERE));
    }

    #[test]
    fn what_was_kept_is_the_home_however_late_it_comes() {
        let kept = Home {
            device: ben(),
            address: direct(HERE),
            missing: limits::HOME_MISSING,
        };
        // Where it has signed in since the start, and whether an hour elsewhere moves its home.
        for (at, moves) in [(None, true), (Some(THERE), true), (Some(HERE), false)] {
            let mut world = World::default();
            if let Some(at) = at {
                world.signs_in(at);
            }
            world.now += 60;
            let now = Duration::from_secs(world.now);
            world.homes.restore(now, kept.clone(), None);
            assert!(world.is_home(HERE) && !world.is_home(THERE), "{at:?}");
            world.stays(FURTHER, HOUR);
            assert_eq!(world.is_home(FURTHER), moves, "{at:?}");
        }
    }

    #[test]
    fn where_a_device_was_signed_in_is_a_home_for_one_without() {
        for (home, expected) in [(None, THERE), (Some(HERE), HERE)] {
            let mut world = World::default();
            if let Some(home) = home {
                world.signs_in(home);
            }
            let at = direct(THERE);
            let digest = digest("ben's");
            world
                .homes
                .was_signed_in(Duration::ZERO, &ben(), &digest, at);
            assert!(world.is_home(expected), "{home:?}");
        }
    }

    #[test]
    fn only_the_server_ends_a_home() {
        let (old, new) = (digest("ben's"), digest("another"));
        for (phone, ends) in [(None, true), (Some(&new), true), (Some(&old), false)] {
            for is_from_server in [false, true] {
                let mut world = World::new();
                world.homes.set_site(is_from_server, |_| phone);
                assert_eq!(world.is_home(HERE), !(ends && is_from_server));
            }
        }
        // After a restart, the first site that has the phone says which password is the old one.
        let mut world = World::new();
        world.restarts();
        world.homes.set_site(false, |_| None);
        world.homes.set_site(false, |_| Some(&old));
        world.homes.set_site(true, |_| Some(&old));
        assert!(world.is_home(HERE));
        world.homes.set_site(true, |_| Some(&new));
        assert!(!world.is_home(HERE));
        // Then the next sign-in has it.
        world.signs_in(THERE);
        assert!(world.is_home(THERE));
    }

    #[test]
    fn an_address_is_the_same_as_a_socket_for_both_kinds_says_it() {
        let mapped = "::ffff:192.168.1.12";
        for (home, at) in [(HERE, mapped), (mapped, HERE)] {
            let mut world = World::default();
            world.signs_in(home);
            assert!(world.is_home(at), "{home} {at}");
        }
    }

    /// Somebody else can be there who comes over TLS, and the other way round.
    #[test]
    fn the_same_address_by_another_way_is_not_the_home() {
        for (home, other) in [
            (direct(HERE), Where::Front(direct(HERE).ip())),
            (Where::Front(direct(HERE).ip()), direct(HERE)),
        ] {
            let mut homes = Homes::default();
            let digest = digest("ben's");
            homes.signed(Duration::ZERO, &ben(), &digest, home, true);
            assert!(homes.is_at_home(&ben(), home) && !homes.is_at_home(&ben(), other));
            // It moves there like to any other address.
            let now = limits::HOME_MISSING;
            assert!(!homes.signed(now, &ben(), &digest, other, true));
            assert!(homes.signed(now + limits::HOME_STAYS, &ben(), &digest, other, true));
            assert!(homes.is_at_home(&ben(), other) && !homes.is_at_home(&ben(), home));
            // And it is still that one after a start.
            let kept = homes.to_keep(now);
            let mut homes = Homes::default();
            for kept in kept {
                homes.restore(Duration::ZERO, kept, None);
            }
            assert!(homes.is_at_home(&ben(), other) && !homes.is_at_home(&ben(), home));
        }
    }

    #[test]
    fn there_are_only_so_many_homes() {
        let mut homes = Homes::default();
        for n in 0..limits::PHONES_SIGNED_IN + 1 {
            let kept = Home {
                device: DeviceId::parse(&format!("d{n:016x}")).unwrap(),
                address: direct(HERE),
                missing: Duration::ZERO,
            };
            homes.restore(Duration::ZERO, kept, None);
        }
        assert_eq!(homes.0.len(), limits::PHONES_SIGNED_IN);
    }
}
