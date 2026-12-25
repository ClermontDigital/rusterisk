//! While neither the server nor the disk has told us which phones there are.

use types::limits;

use super::{registering::with_a_trunk, *};

const SERVER: &str = "sip:192.168.1.2";
const PEOPLE: &[(&str, &str)] = &[(ANNA, "anna's"), (BEN, "ben's")];

pub fn without_a_list() -> World {
    let mut small = Site::clone(&site(&[]));
    small.revision = 0;
    World::with(Arc::new(small))
}

/// One with the right password, one with a wrong one, and one that nobody knows.
fn phones() -> [Phone; 3] {
    [
        Phone::anna(),
        Phone::new(BEN, "not his", BEN_AT),
        Phone::new("d00000000000000ff", "any", "192.168.1.13:5060"),
    ]
}

/// Asks for a challenge if it has none, and gives the request that answers it.
fn signs_in(world: &mut World, phone: &mut Phone) -> String {
    let to = format!("<sip:{}@192.168.1.2>", phone.id);
    let contact = format!("Contact: <sip:{}@{}>\r\n", phone.id, phone.at);
    phone.signed(world, "REGISTER", SERVER, &to, &contact)
}

fn the_list_comes(world: &mut World) {
    world.act(|sip, now, out| sip.site_from_server(now, site(PEOPLE), out));
}

#[test]
fn a_phone_gets_no_reply_and_its_own_repeat_signs_it_in() {
    let mut world = without_a_list();
    let mut phones = phones();
    // More than there may be with a wrong password.
    let requests = phones.each_mut().map(|phone| {
        for _ in 0..limits::FAILURES {
            signs_in(&mut world, phone);
            world.nothing_went_out();
        }
        signs_in(&mut world, phone)
    });
    world.nothing_went_out();
    world.no_event();
    assert_eq!(world.sip.next_due(), None, "something was kept");

    the_list_comes(&mut world);
    for (phone, request) in phones.iter().zip(&requests) {
        world.send(&phone.at, request);
        let is_right = phone.password == "anna's";
        world.got_one(&phone.at, if is_right { "200" } else { "401" });
    }
    let SignalEvent::Registered { device, .. } = world.event() else {
        panic!("nobody has signed in");
    };
    assert_eq!(device.as_str(), ANNA);
}

/// Then a phone knows that it is not its password, and it may call again at once.
#[test]
fn an_ordinary_call_gets_503_from_whomever_it_is() {
    let mut world = without_a_list();
    let counts = format!("{:?}", world.sip.dials);
    let mut phones = phones();
    let replies = phones.each_mut().map(|phone| {
        phone.invite(&mut world, "102");
        let no = world.got_one(&phone.at, "503");
        let names: Vec<&str> = no
            .text
            .lines()
            .filter_map(|line| line.split(": ").next())
            .collect();
        names.join(" ")
    });
    assert!(
        replies.iter().all(|reply| *reply == replies[0]),
        "{replies:?}"
    );
    assert!(!replies[0].contains("Retry-After"));
    world.no_event();
    world.no_leg_is_left();
    assert_eq!(format!("{:?}", world.sip.dials), counts);

    the_list_comes(&mut world);
    let [anna, ..] = &mut phones;
    anna.invite(&mut world, "102");
    world.got_one(ANNA_AT, "100");
}

#[test]
fn only_a_good_challenge_counts() {
    let mut world = without_a_list();
    let [mut anna, ..] = phones();
    signs_in(&mut world, &mut anna);
    world.wait(limits::CHALLENGE_TIME.as_secs_f64());
    signs_in(&mut world, &mut anna);
    let stale = world.got_one(ANNA_AT, "401");
    assert!(stale.header("WWW-Authenticate").contains("stale=true"));
    anna.take_challenge(&stale);
    signs_in(&mut world, &mut anna);
    world.nothing_went_out();
    // It was made for another address.
    anna.at = BEN_AT.into();
    signs_in(&mut world, &mut anna);
    world.got_one(BEN_AT, "401");
}

/// It says that there are no phones, or which ones.
#[test]
fn a_list_from_the_server_is_a_list() {
    for people in [&[][..], &PEOPLE[1..]] {
        let mut world = without_a_list();
        world.act(|sip, now, out| sip.site_from_server(now, site(people), out));
        let mut anna = Phone::anna();
        signs_in(&mut world, &mut anna);
        world.got_one(ANNA_AT, "401");
        anna.invite(&mut world, "102");
        world.got_one(ANNA_AT, "401");
    }
}

#[test]
fn the_log_says_once_a_minute_that_there_is_no_list() {
    let lines = Lines::default();
    with_log(&lines, || {
        let mut world = without_a_list();
        for _ in 0..2 {
            for phone in &mut phones() {
                signs_in(&mut world, phone);
                phone.invite(&mut world, "102");
                world.packets.clear();
            }
            world.wait(limits::EMERGENCY_LOG_EVERY.as_secs_f64());
        }
    });
    let lines = lines.lock().unwrap();
    let [first, second] = &lines[..] else {
        panic!("{lines:?}");
    };
    for (line, unsaid) in [(first, "unsaid=0 "), (second, "unsaid=5 ")] {
        assert!(
            line.starts_with("ERROR ") && line.contains("knows of no phone that may"),
            "{line}"
        );
        assert!(line.contains(unsaid), "{line}");
        // Of a phone it says nothing.
        assert!(
            !line.contains("d000") && !line.contains("192.168"),
            "{line}"
        );
    }
}

/// Nobody else says that somebody has called for help, because a trunk is no phone.
#[test]
fn a_call_for_help_from_the_address_of_a_trunk_gets_503_and_has_a_line_of_its_own() {
    let mut small = Site::clone(&with_a_trunk("192.168.1.11"));
    small.revision = 0;
    small.extensions.clear();
    for other in ["192.168.1.12", "192.168.1.13"] {
        small.trunks[0].networks.push(other.parse().unwrap());
    }
    let small = Arc::new(small);
    let lines = Lines::default();
    with_log(&lines, || {
        let mut world = World::with(small);
        for _ in 0..2 {
            for phone in &mut phones() {
                phone.invite(&mut world, "000");
                let no = world.got_one(&phone.at, "503");
                assert!(no.all("Retry-After").is_empty());
                world.no_event();
            }
            world.wait(limits::EMERGENCY_LOG_EVERY.as_secs_f64());
        }
    });
    let lines = lines.lock().unwrap();
    let lines: Vec<&String> = lines.iter().filter(|it| it.contains("not taken")).collect();
    let [first, second] = lines[..] else {
        panic!("{lines:?}");
    };
    for (line, unsaid) in [(first, "unsaid=0 "), (second, "unsaid=2 ")] {
        for part in [
            "ERROR ",
            unsaid,
            "address=192.168.1.11 ",
            "knows of no phone that may",
        ] {
            assert!(line.contains(part), "no {part:?} in {line}");
        }
        assert!(!line.contains("d000"), "{line}");
    }
}
