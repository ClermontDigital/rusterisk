//! What the status says of a phone that signs in from two places.

use super::*;

const HOME: &str = "192.168.1.12:5060";
const THERE: &str = "192.168.1.99:5060";
const PEOPLE: &[(&str, &str)] = &[(ANNA, "anna's"), (BEN, "ben's")];

/// Two phones with the same password.
fn two(id: &'static str, password: &'static str, at: [&str; 2]) -> [Phone; 2] {
    let [mut first, mut second] = at.map(|at| Phone::new(id, password, at));
    (first.starts, second.starts) = (1, 2);
    [first, second]
}

fn a_minute_goes_by(world: &mut World) {
    world.wait(60.0);
    world.packets.clear();
    world.events.clear();
}

fn signs_in(world: &mut World, phone: &mut Phone) {
    phone.nonce.clear();
    phone.register(world);
    a_minute_goes_by(world);
}

fn calls(world: &mut World, phone: &mut Phone, number: &str) {
    phone.nonce.clear();
    phone.invite(world, number);
    world.got_one(&phone.at, "100");
    let SignalEvent::Called { leg, .. } = world.event() else {
        panic!("no call");
    };
    world.end(leg, Cause::NotFound);
    a_minute_goes_by(world);
}

/// The other place of this phone, as the status names it.
fn also_at(world: &World, id: &str) -> Option<String> {
    let phones = world.phones();
    let mut phones = phones.iter().filter(|phone| phone.device.as_str() == id);
    let phone = phones.next().expect("it is signed in");
    phone.also_at.map(|at| format!("{at}:5060"))
}

/// Both sign in twice.
fn take_turns(world: &mut World, phones: &mut [Phone; 2]) {
    for _ in 0..2 {
        for phone in &mut *phones {
            signs_in(world, phone);
        }
    }
}

#[test]
fn two_phones_with_one_password_have_two_places() {
    let mut world = World::new();
    signs_in(&mut world, &mut Phone::anna());
    let mut phones = two(BEN, "ben's", [HOME, THERE]);
    let expected = [[None, None], [None, Some(HOME)], [Some(THERE), Some(HOME)]];
    for expected in expected {
        for (phone, expected) in phones.iter_mut().zip(expected) {
            signs_in(&mut world, phone);
            assert_eq!(also_at(&world, BEN).as_deref(), expected);
        }
    }
    assert_eq!(also_at(&world, ANNA), None);
}

#[test]
fn whoever_only_calls_has_a_place_too() {
    for number in ["101", "000"] {
        let mut world = World::new();
        let [mut ben, mut other] = two(BEN, "ben's", [HOME, THERE]);
        signs_in(&mut world, &mut ben);
        for expected in [None, Some(THERE)] {
            calls(&mut world, &mut other, number);
            assert_eq!(also_at(&world, BEN), None);
            signs_in(&mut world, &mut ben);
            assert_eq!(also_at(&world, BEN).as_deref(), expected, "{number}");
        }
    }
}

#[test]
fn a_phone_counts_its_register_that_gets_a_challenge() {
    let mut world = World::new();
    let [mut ben, mut other] = two(BEN, "ben's", [HOME, THERE]);
    signs_in(&mut world, &mut ben);
    other.starts = ben.starts;
    for expected in [None, Some(THERE)] {
        // It signs with the number that Ben's next question has.
        other.n = ben.n - 1;
        signs_in(&mut world, &mut other);
        assert_eq!(other.n, ben.n + 1);
        signs_in(&mut world, &mut ben);
        assert_eq!(also_at(&world, BEN).as_deref(), expected);
    }
}

#[test]
fn whoever_lacks_the_password_has_no_place() {
    let mut world = World::new();
    let [mut ben, mut other] = two(BEN, "ben's", [HOME, THERE]);
    other.password = "wrong";
    signs_in(&mut world, &mut ben);
    let register = ("REGISTER", "sip:192.168.1.2");
    let invite = ("INVITE", "sip:101@192.168.1.2");
    for (method, uri) in [register, invite, register, invite] {
        other.nonce.clear();
        let headers = format!("Contact: <sip:{BEN}@{THERE}>\r\n");
        let to = format!("<sip:{BEN}@192.168.1.2>");
        other.signed(&mut world, method, uri, &to, &headers);
        world.got_one(THERE, "401");
        world.no_event();
        signs_in(&mut world, &mut ben);
        assert_eq!(also_at(&world, BEN), None);
    }
    // It can call for help all the same, and that says nothing about Ben's phone.
    for _ in 0..3 {
        calls(&mut world, &mut other, "000");
        signs_in(&mut world, &mut ben);
        assert_eq!(also_at(&world, BEN), None);
    }
}

#[test]
fn one_phone_that_moves_to_and_fro_has_one_place() {
    // With one Call-ID, or with a new one at each address.
    for is_new in [false, true] {
        for (calls_before, calls_after) in [(false, false), (false, true), (true, false)] {
            let mut world = World::new();
            let mut ben = Phone::ben();
            for n in 0..20 {
                ben.at = [HOME, THERE][n % 2].into();
                ben.starts += u32::from(is_new);
                if calls_before {
                    calls(&mut world, &mut ben, "101");
                }
                signs_in(&mut world, &mut ben);
                if calls_after {
                    calls(&mut world, &mut ben, "101");
                }
                assert_eq!(also_at(&world, BEN), None, "{is_new} {n}");
            }
        }
    }
}

#[test]
fn a_new_password_ends_the_second_place() {
    let other = [PEOPLE[0], (BEN, "another")];
    for (devices, password) in [(&other[..], "another"), (&PEOPLE[..1], "ben's")] {
        let mut world = World::new();
        let mut phones = two(BEN, "ben's", [HOME, THERE]);
        take_turns(&mut world, &mut phones);
        // The same site once more changes nothing.
        world.act(|sip, now, out| sip.site_from_server(now, site(PEOPLE), out));
        assert_eq!(also_at(&world, BEN).as_deref(), Some(HOME));
        world.act(|sip, now, out| sip.site_from_server(now, site(devices), out));
        assert_eq!(world.phones(), []);
        if password == "ben's" {
            world.act(|sip, now, out| sip.site_from_server(now, site(PEOPLE), out));
        }
        world.events.clear();
        let [ben, _] = &mut phones;
        ben.password = password;
        for _ in 0..3 {
            signs_in(&mut world, ben);
            assert_eq!(also_at(&world, BEN), None, "{password}");
        }
    }
}

#[test]
fn an_app_has_no_second_place() {
    let mut app = Site::clone(&site(PEOPLE));
    app.extensions[1].devices[0].kind = DeviceKind::App;
    let mut world = World::with(Arc::new(app));
    let mut phones = two(BEN, "ben's", [HOME, THERE]);
    for _ in 0..3 {
        take_turns(&mut world, &mut phones);
        assert_eq!(also_at(&world, BEN), None);
    }
}

#[test]
fn two_phones_can_have_the_same_two_places() {
    let mut world = World::new();
    let mut anna = two(ANNA, "anna's", ["192.168.1.12:5061", "192.168.1.99:5061"]);
    let mut ben = two(BEN, "ben's", [HOME, THERE]);
    for _ in 0..2 {
        take_turns(&mut world, &mut anna);
        take_turns(&mut world, &mut ben);
    }
    for id in [ANNA, BEN] {
        assert_eq!(also_at(&world, id).as_deref(), Some(HOME));
    }
}
