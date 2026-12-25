//! Where the phones are at home.

use std::net::IpAddr;

use types::{Presence, Registration, limits};

use super::*;
use crate::Home;

const HOME: &str = "192.168.1.12";
const THERE: &str = "192.168.1.99";
const LEAVES: &str = "Contact: *\r\nExpires: 0\r\n";
const PEOPLE: &[(&str, &str)] = &[(ANNA, "anna's"), (BEN, "ben's")];

fn is_ben_at_home(world: &World, at: &str) -> bool {
    let ben = DeviceId::parse(BEN).unwrap();
    world.sip.is_at_home(&ben, at.parse().unwrap())
}

#[track_caller]
fn is_at_home(world: &World, home: &str) {
    for at in [HOME, THERE] {
        assert_eq!(is_ben_at_home(world, at), at == home, "{at}");
    }
}

/// Signs in there with a port of its own, and hears this.
#[track_caller]
fn signs(world: &mut World, at: &str, to: &str, more: &str, code: &str) {
    let mut ben = Phone::new(BEN, "ben's", at);
    // Nothing that it sends looks like something that it has sent before.
    ben.n = u32::try_from(world.now.as_millis()).unwrap();
    ben.starts = ben.n;
    let to = format!("<sip:{to}@a>");
    ben.signed(world, "REGISTER", "sip:192.168.1.2", &to, more);
    world.got_one(at, code);
    world.events.clear();
    world.wait(1.0);
    world.packets.clear();
    world.events.clear();
}

fn signs_in(world: &mut World, at: &str) {
    let here = format!("Contact: <sip:{BEN}@{at}>\r\n");
    signs(world, at, BEN, &here, "200");
}

fn kept(world: &mut World) -> (Vec<Home>, Vec<Registration>) {
    let mut kept = Default::default();
    world.act(|sip, now, _| kept = (sip.homes(now), sip.registrations(now)));
    kept
}

/// How long Ben's phone is missing at its home.
fn missing(world: &mut World) -> f64 {
    let (homes, _) = kept(world);
    assert_eq!(homes.len(), 1);
    assert_eq!(homes[0].address, HOME.parse::<IpAddr>().unwrap());
    homes[0].missing.as_secs_f64()
}

#[test]
fn a_phone_is_at_home_where_it_has_signed_in_first() {
    let mut world = World::new();
    is_at_home(&world, "nowhere");
    // Whoever only signs out is nowhere.
    signs(&mut world, "192.168.1.12:5060", BEN, LEAVES, "200");
    is_at_home(&world, "nowhere");
    signs_in(&mut world, "192.168.1.12:5060");
    is_at_home(&world, HOME);
    // Another port is no other address, and it stays at home while it is signed in elsewhere.
    for at in ["192.168.1.12:40001", "192.168.1.99:5060", "192.168.1.99:1"] {
        signs_in(&mut world, at);
        is_at_home(&world, HOME);
    }
    signs(&mut world, "192.168.1.99:5060", BEN, LEAVES, "200");
    is_at_home(&world, HOME);
    // Its time is over.
    signs_in(&mut world, "192.168.1.12:5060");
    world.phones_say_yes = false;
    world.wait(4000.0);
    assert_eq!(world.phones(), []);
    is_at_home(&world, HOME);
}

/// Also one that signs out, and one that is refused.
#[test]
fn every_signed_register_from_home_counts_as_being_there() {
    let mut world = World::new();
    signs_in(&mut world, "192.168.1.12:5060");
    signs_in(&mut world, "192.168.1.99:5060");
    world.wait(100.0);
    assert_eq!(missing(&mut world), 102.0);
    for (to, more, code) in [(BEN, LEAVES, "200"), (ANNA, "", "403"), (BEN, "", "200")] {
        world.wait(100.0);
        world.packets.clear();
        signs(&mut world, "192.168.1.12:40001", to, more, code);
        assert_eq!(missing(&mut world), 1.0, "{code}");
    }
}

#[test]
fn a_register_that_is_one_too_many_counts_as_being_there() {
    let mut world = World::new();
    signs_in(&mut world, "192.168.1.12:5060");
    world.wait(100.0);
    world.packets.clear();
    let mut ben = Phone::ben();
    ben.starts = 2;
    let to = format!("<sip:{BEN}@a>");
    for _ in 0..limits::REQUESTS_PER_SECOND {
        ben.signed(&mut world, "REGISTER", "sip:192.168.1.2", &to, "");
        world.got_one(BEN_AT, "200");
    }
    world.wait(0.5);
    world.packets.clear();
    assert_eq!(missing(&mut world), 0.5);
    ben.signed(&mut world, "REGISTER", "sip:192.168.1.2", &to, "");
    world.got_one(BEN_AT, "500");
    assert_eq!(missing(&mut world), 0.0);
}

#[test]
fn a_call_says_whether_it_comes_from_home() {
    for number in ["101", "000"] {
        let mut world = World::new();
        for (signs_in_first, at, is_home) in [
            (false, "192.168.1.12:5060", false),
            (true, "192.168.1.12:5060", true),
            (false, "192.168.1.99:5060", false),
            (true, "192.168.1.99:5060", false),
            (false, "192.168.1.12:40001", true),
        ] {
            if signs_in_first {
                signs_in(&mut world, at);
            }
            let mut ben = Phone::new(BEN, "ben's", at);
            ben.n = u32::try_from(world.now.as_millis()).unwrap() + 10;
            ben.invite(&mut world, number);
            world.got_one(at, "100");
            let SignalEvent::Called {
                leg, is_at_home, ..
            } = world.event()
            else {
                panic!("no call");
            };
            assert_eq!(is_at_home, is_home, "{number} from {at}");
            world.end(leg, Cause::NotFound);
            world.wait(40.0);
            world.packets.clear();
            world.events.clear();
        }
    }
}

#[test]
fn a_home_is_kept_for_a_restart() {
    let mut world = World::new();
    signs_in(&mut world, "192.168.1.12:5060");
    signs_in(&mut world, "192.168.1.99:5060");
    let (homes, phones) = kept(&mut world);
    // The phone was signed out by then, or its time ran out while nobody was there.
    for phones in [phones.clone(), Vec::new()] {
        let mut world = World::new();
        world.act(|sip, now, _| sip.restore_homes(now, homes.clone()));
        world.act(|sip, now, out| sip.restore(now, phones, out));
        is_at_home(&world, HOME);
        signs_in(&mut world, "192.168.1.99:5060");
        is_at_home(&world, HOME);
    }
    // A file from before there were homes.
    let mut world = World::new();
    world.act(|sip, now, out| sip.restore(now, phones, out));
    is_at_home(&world, THERE);
}

#[test]
fn a_place_counts_only_with_the_password_that_the_phone_has_signed_in_with() {
    let mut world = World::new();
    signs_in(&mut world, "192.168.1.12:5060");
    let (_, phones) = kept(&mut world);
    let other = [PEOPLE[0], (BEN, "another")];
    for (site, home) in [(site(&other), "nowhere"), (site(PEOPLE), HOME)] {
        let mut world = World::with(site);
        let kept = phones.clone();
        world.act(|sip, now, out| sip.restore(now, kept, out));
        assert_eq!(world.phones().is_empty(), home == "nowhere");
        is_at_home(&world, home);
    }
    // The same place, with the new one.
    world.act(|sip, now, out| sip.site(now, site(&other), out));
    assert_eq!(kept(&mut world).1, []);
    world.events.clear();
    // The disk can be slow at a start.
    world.act(|sip, now, out| sip.restore(now, phones, out));
    assert_eq!(kept(&mut world).1, []);
    Phone::new(BEN, "another", BEN_AT).register(&mut world);
    let (_, phones) = kept(&mut world);
    assert_eq!(phones[0].signed_with, signed_with(BEN, "another"));
}

/// The disk can be slow at a start.
#[test]
fn a_home_that_was_kept_may_come_after_the_first_sign_in() {
    let mut world = World::new();
    signs_in(&mut world, "192.168.1.12:5060");
    let (homes, phones) = kept(&mut world);
    let mut world = World::new();
    signs_in(&mut world, "192.168.1.99:5060");
    is_at_home(&world, THERE);
    // Where it was signed in says nothing about its home.
    world.act(|sip, now, out| sip.restore(now, phones, out));
    is_at_home(&world, THERE);
    world.act(|sip, now, _| sip.restore_homes(now, homes));
    is_at_home(&world, HOME);
    // It rings where it is now.
    assert_eq!(world.phones().len(), 1);
    assert_eq!(world.phones()[0].address, THERE.parse::<IpAddr>().unwrap());
    signs_in(&mut world, "192.168.1.99:5060");
    is_at_home(&world, HOME);
    // A new password ends this one like any other.
    let other = [PEOPLE[0], (BEN, "another")];
    world.act(|sip, now, out| sip.site_from_server(now, site(&other), out));
    is_at_home(&world, "nowhere");
}

/// Ben's phone has a home, and was not there for so long that it can move.
fn away_for_long() -> World {
    let mut world = World::new();
    let home = Home {
        device: DeviceId::parse(BEN).unwrap(),
        address: HOME.parse().unwrap(),
        missing: limits::HOME_MISSING,
    };
    world.act(|sip, now, _| sip.restore_homes(now, vec![home]));
    world
}

/// The hour has to be one in which it was signed in there all the time.
#[test]
fn a_phone_that_was_signed_out_in_between_has_not_stayed() {
    for how in ["its time runs out", "a site lacks it", "it signs out"] {
        let mut world = away_for_long();
        signs_in(&mut world, "192.168.1.99:5060");
        match how {
            "its time runs out" => world.phones_say_yes = false,
            "a site lacks it" => {
                world.act(|sip, now, out| sip.site(now, site(&PEOPLE[..1]), out));
                world.act(|sip, now, out| sip.site_from_server(now, site(PEOPLE), out));
            }
            _ => signs(&mut world, "192.168.1.99:5060", BEN, LEAVES, "200"),
        }
        world.wait(2.0 * limits::HOME_STAYS.as_secs_f64());
        assert_eq!(world.phones(), [], "{how}");
        world.packets.clear();
        world.events.clear();
        signs_in(&mut world, "192.168.1.99:5060");
        is_at_home(&world, HOME);
    }
}

/// Whoever reads that has to look for a move of long ago, and not for one of today.
#[test]
fn the_log_says_why_a_home_has_moved() {
    let mut world = away_for_long();
    let start = world.now;
    let lines = Lines::default();
    let mut moved = Vec::new();
    with_log(&lines, || {
        while moved.is_empty() && world.now - start < 2 * limits::HOME_STAYS {
            world.wait(200.0);
            signs_in(&mut world, "192.168.1.99:5060");
            moved = std::mem::take(&mut *lines.lock().unwrap());
            moved.retain(|line| line.contains("home"));
            is_at_home(&world, if moved.is_empty() { HOME } else { THERE });
        }
    });
    assert!(world.now - start > limits::HOME_STAYS);
    let [line] = &moved[..] else {
        panic!("not one: {moved:?}");
    };
    let days = limits::HOME_MISSING.as_secs() / (24 * 60 * 60);
    let why = format!("not signed in at its old address for {days} days, so its home is this one");
    assert!(line.contains(&why), "{line}");
    assert!(line.contains("address=192.168.1.99"), "{line}");
}

/// One from the disk can be older, and may not have all phones.
#[test]
fn only_a_site_from_the_server_ends_a_home() {
    let (nobody, other) = (&PEOPLE[..1], [PEOPLE[0], (BEN, "another")]);
    let mut world = World::new();
    signs_in(&mut world, "192.168.1.12:5060");
    for devices in [nobody, &other[..], PEOPLE] {
        world.act(|sip, now, out| sip.site(now, site(devices), out));
        world.act(|sip, now, out| sip.site_from_server(now, site(PEOPLE), out));
        world.events.clear();
        signs_in(&mut world, "192.168.1.99:5060");
        is_at_home(&world, HOME);
    }
    for devices in [nobody, &other[..]] {
        let mut world = World::new();
        signs_in(&mut world, "192.168.1.12:5060");
        world.act(|sip, now, out| sip.site_from_server(now, site(devices), out));
        is_at_home(&world, "nowhere");
        world.act(|sip, now, out| sip.site_from_server(now, site(PEOPLE), out));
        world.events.clear();
        signs_in(&mut world, "192.168.1.99:5060");
        is_at_home(&world, THERE);
    }
}

/// They have no address that stays. So all of them are one, and nothing is kept.
#[test]
fn an_app_is_at_home_everywhere() {
    for kind in [DeviceKind::App, DeviceKind::Browser] {
        let mut app = Site::clone(&site(PEOPLE));
        app.extensions[1].devices[0].kind = kind;
        let mut world = World::with(Arc::new(app));
        if kind == DeviceKind::App {
            signs_in(&mut world, "192.168.1.12:5060");
        }
        assert!([HOME, THERE].iter().all(|at| is_ben_at_home(&world, at)));
        assert_eq!(kept(&mut world).0, []);
    }
}

/// Whether a phone is there is about where it is now.
#[test]
fn a_phone_away_from_home_is_asked_where_it_is() {
    let mut world = World::new();
    signs_in(&mut world, "192.168.1.12:5060");
    let there = "192.168.1.99:5060";
    let mut ben = Phone::new(BEN, "ben's", there);
    ben.starts = 2;
    let contact = ben.register(&mut world);
    is_at_home(&world, HOME);
    let leg = leg(1);
    call(&mut world, leg, contact);
    let invite = world.got_one(there, "INVITE");
    world.send(there, &invite.reply("200 OK", "ben", ANSWER));
    world.got_one(there, "ACK");
    world.wait(65.0);
    // It says nothing in the call. Outside of it, it replies, and then not any more.
    for (says_yes, phone) in [(true, Presence::Mute), (false, Presence::Gone)] {
        world.phones_say_yes = says_yes;
        world.wait(1.0);
        world.events.clear();
        world.order(SignalOrder::Ask { leg });
        world.wait(32.0);
        world.packets.clear();
        assert!(world.events.contains(&SignalEvent::Asked { leg, phone }));
    }
}
