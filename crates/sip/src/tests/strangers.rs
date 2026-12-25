//! Calls for help from phones on a local network that cannot sign in.

use types::{WayIn, limits};

use super::{no_list::without_a_list, registering::with_a_trunk, room::counts_in_vain, *};

const NUMBER: &str = "sip:000@192.168.1.2";
const TO: &str = "<sip:000@192.168.1.2>";
const PEOPLE: &[(&str, &str)] = &[(ANNA, "anna's"), (BEN, "ben's")];

/// What can follow on `Authorization`. `NONCE` is the challenge.
const ANSWERS: [&str; 8] = [
    // The name of a phone, and a wrong password.
    "Digest username=\"d00000000000000a1\", realm=\"rusterisk\", nonce=\"NONCE\", \
     uri=\"sip:000@192.168.1.2\", response=\"00000000000000000000000000000000\", algorithm=MD5, \
     cnonce=\"c0\", qop=auth, nc=00000001",
    // A name that nobody has.
    "Digest username=\"d00000000000000ff\", realm=\"rusterisk\", nonce=\"NONCE\", \
     uri=\"sip:000@192.168.1.2\", response=\"00000000000000000000000000000000\", algorithm=MD5, \
     cnonce=\"c0\", qop=auth, nc=00000001",
    // A phone without any settings.
    "Digest username=\"\", realm=\"rusterisk\", nonce=\"NONCE\", uri=\"sip:000@192.168.1.2\", \
     response=\"\", algorithm=MD5, cnonce=\"\", qop=auth, nc=00000001",
    // One that knows only the oldest form of a signature.
    "Digest username=\"anna\", realm=\"rusterisk\", nonce=\"NONCE\", uri=\"sip:000@192.168.1.2\", \
     response=\"00000000000000000000000000000000\"",
    "Digest username=\"anna\", realm=\"another\", nonce=\"NONCE\", uri=\"sip:000@192.168.1.2\", \
     response=\"00000000000000000000000000000000\", qop=auth, cnonce=\"c0\", nc=00000001",
    "Digest username=\"anna\", realm=\"rusterisk\", nonce=\"NONCE\", algorithm=SHA-256, \
     uri=\"sip:000@192.168.1.2\", response=\"0\", qop=auth, cnonce=\"c0\", nc=00000001",
    "Digest nonce=\"NONCE\"",
    "Digest nonce=\"NONCE\", username=\"anna, realm=\"rusterisk\"",
];

/// Whether there is a list of phones, and what the owner has set. In each of these a phone can call
/// for help without a sign-in.
const OPEN: [(bool, bool); 3] = [(true, true), (false, true), (false, false)];
/// Here it cannot.
const CLOSED: (bool, bool) = (true, false);

fn world((has_list, setting): (bool, bool)) -> World {
    let mut world = match has_list {
        true => World::new(),
        false => without_a_list(),
    };
    world.sip.settings.emergency_without_sign_in = setting;
    world
}

/// What was left of a site, in which only Anna's phone counts. The owner has set `no`.
fn what_is_left() -> World {
    let mut site = Site::clone(&site(&PEOPLE[..1]));
    site.revision = 0;
    let mut world = World::with(Arc::new(site));
    world.sip.settings.emergency_without_sign_in = false;
    world
}

fn the_list_comes(world: &mut World) {
    world.act(|sip, now, out| sip.site_from_server(now, site(PEOPLE), out));
}

/// It gives the name of Anna's phone, and has a wrong password.
fn stranger(at: &str) -> Phone {
    Phone::new(ANNA, "not hers", at)
}

fn more() -> String {
    format!("Contact: <sip:a@b>\r\n{}", with_body(OFFER))
}

fn counts(world: &World) -> String {
    format!("{:?}", world.sip.dials)
}

/// An `INVITE` with this in it. `NONCE` becomes the challenge that the phone has.
fn invite_with(phone: &mut Phone, answer: &str) -> String {
    let nonce = std::mem::take(&mut phone.nonce);
    let answer = answer.replace("NONCE", &nonce);
    let more = format!("Authorization: {answer}\r\n{}", more());
    phone.request("INVITE", NUMBER, TO, &more)
}

fn is_stale(challenge: &Got) -> bool {
    let challenge = challenge.header("WWW-Authenticate");
    challenge.contains("stale=true")
}

/// The call goes on, and the exchange knows that nobody has signed it.
#[track_caller]
fn is_called(world: &mut World, at: &str) -> LegId {
    world.got_one(at, "100");
    let event = world.event();
    let SignalEvent::Called {
        leg,
        from: types::Caller::Stranger(WayIn::LocalNetwork),
        address,
        is_at_home: false,
        dialled,
        ..
    } = &event
    else {
        panic!("{event:?}");
    };
    assert_eq!(*address, path(at).remote().unwrap().ip());
    assert_eq!((leg.lane, dialled.as_str()), (Lane::Emergency, "000"));
    *leg
}

#[test]
fn any_answer_to_a_challenge_is_enough_for_one_call() {
    for state in OPEN {
        for answer in ANSWERS {
            let (mut world, mut phone) = (world(state), Phone::anna());
            let before = counts(&world);
            world.send(ANNA_AT, &phone.request("INVITE", NUMBER, TO, &more()));
            let challenge = world.got_one(ANNA_AT, "401");
            assert!(!is_stale(&challenge));
            world.no_event();
            assert_eq!(counts(&world), before);

            phone.take_challenge(&challenge);
            let invite = invite_with(&mut phone, answer);
            world.send(ANNA_AT, &invite);
            is_called(&mut world, ANNA_AT);

            // The same message is the same call. In another one, the answer is not good any more.
            world.send(ANNA_AT, &invite);
            world.got_one(ANNA_AT, "100");
            let again = invite.replacen("branch=z9hG4bK", "branch=z9hG4bKother", 1);
            world.send(ANNA_AT, &again);
            assert!(is_stale(&world.got_one(ANNA_AT, "401")), "{answer}");
            world.no_event();
        }
    }
}

#[test]
fn whoever_answers_no_challenge_of_its_own_calls_nobody() {
    for state in OPEN.into_iter().chain([CLOSED]) {
        let mut world = world(state);
        let before = counts(&world);
        let [mut anna, mut ben] = [ANNA_AT, BEN_AT].map(stranger);
        for answer in ANSWERS {
            world.send(ANNA_AT, &anna.request("INVITE", NUMBER, TO, &more()));
            let challenge = world.got_one(ANNA_AT, "401");
            assert!(!is_stale(&challenge));
            // It was made for another address.
            ben.take_challenge(&challenge);
            world.send(BEN_AT, &invite_with(&mut ben, answer));
            let own = world.got_one(BEN_AT, "401");
            assert!(is_stale(&own), "{answer}");
            // And this one is too old.
            ben.take_challenge(&own);
            world.wait(limits::CHALLENGE_TIME.as_secs_f64());
            world.send(BEN_AT, &invite_with(&mut ben, answer));
            assert!(is_stale(&world.got_one(BEN_AT, "401")), "{answer}");
        }
        // Whoever is not on a local network gets no reply at all.
        let mut outside = stranger("203.0.113.5:5060");
        let invite = outside.request("INVITE", NUMBER, TO, &more());
        world.send(&outside.at, &invite);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
        assert_eq!(counts(&world), before);
    }
}

#[test]
fn a_call_of_a_stranger_goes_on_like_any_other_and_a_list_does_not_end_it() {
    for state in OPEN {
        let (mut world, mut phone) = (world(state), stranger(ANNA_AT));
        let invite = phone.invite(&mut world, "000");
        let leg = is_called(&mut world, ANNA_AT);
        let caller = Caller { phone, invite, leg };
        answer(&mut world, leg);
        let ok = world.got_one(ANNA_AT, "200");
        world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
        assert_eq!(world.event(), SignalEvent::Confirmed { leg });
        the_list_comes(&mut world);
        world.no_event();
        world.nothing_went_out();

        // It holds the call.
        let hold = caller.within("INVITE", &ok, &with_body(OFFER));
        world.send(ANNA_AT, &hold);
        world.got_one(ANNA_AT, "100");
        let SignalEvent::Offered { id, .. } = world.event() else {
            panic!("no offer");
        };
        let sdp = sdp(ANSWER);
        world.order(SignalOrder::Accept { leg, id, sdp });
        let ok = world.got_one(ANNA_AT, "200");
        world.send(ANNA_AT, &caller.within("ACK", &ok, ""));
        world.send(ANNA_AT, &caller.within("BYE", &ok, ""));
        world.got_one(ANNA_AT, "200");
        assert_eq!(world.event(), gone(leg, Gone::HungUp));
        world.wait(60.0);
        world.no_leg_is_left();
    }
}

/// While nobody can sign in it does not, because nobody could call for help then.
#[test]
fn once_there_is_a_list_the_setting_holds() {
    for setting in [true, false] {
        let mut world = world((false, setting));
        stranger(ANNA_AT).invite(&mut world, "000");
        is_called(&mut world, ANNA_AT);
        the_list_comes(&mut world);
        stranger(BEN_AT).invite(&mut world, "000");
        if setting {
            is_called(&mut world, BEN_AT);
        } else {
            world.got_one(BEN_AT, "401");
            assert_eq!(counts_in_vain(&mut world), (1, 1));
        }
    }
}

#[test]
fn the_setting_holds_once_there_is_a_whole_site() {
    let mut world = what_is_left();
    assert!(world.sip.strangers_may_call_anyway());
    // Its password is right, and it is not in there.
    Phone::ben().invite(&mut world, "000");
    is_called(&mut world, BEN_AT);
    Phone::anna().invite(&mut world, "000");
    world.got_one(ANNA_AT, "100");
    let event = world.event();
    let SignalEvent::Called {
        from: types::Caller::Device(device),
        ..
    } = &event
    else {
        panic!("{event:?}");
    };
    assert_eq!(device.as_str(), ANNA);
    // Any other call has to be signed.
    let mut other = stranger("192.168.1.13:5060");
    other.invite(&mut world, "102");
    world.got_one(&other.at, "401");
    world.no_event();

    the_list_comes(&mut world);
    assert!(!world.sip.strangers_may_call_anyway());
    other.invite(&mut world, "000");
    world.got_one(&other.at, "401");
    assert_eq!(counts_in_vain(&mut world), (1, 1));
}

#[test]
fn the_status_hears_when_the_setting_does_not_hold() {
    for state in OPEN {
        let world = world(state);
        let is_anyway = state == (false, false);
        assert_eq!(
            world.sip.strangers_may_call_anyway(),
            is_anyway,
            "{state:?}"
        );
    }
    assert!(!world(CLOSED).sip.strangers_may_call_anyway());
}

#[test]
fn the_owner_can_say_that_only_phones_that_have_signed_in_call_for_help() {
    let lines = Lines::default();
    with_log(&lines, || {
        let mut world = world(CLOSED);
        let mut phone = stranger(ANNA_AT);
        for _ in 0..3 {
            world.wait(1.0);
            phone.invite(&mut world, "000");
            // As for any other call that is not signed.
            let no = world.got_one(ANNA_AT, "401");
            assert!(!is_stale(&no));
            let event = world.event();
            let SignalEvent::InVain {
                from: types::Caller::Stranger(WayIn::LocalNetwork),
                address,
                is_at_home: false,
                count: 1,
                ..
            } = &event
            else {
                panic!("{event:?}");
            };
            assert_eq!(address.to_string(), "192.168.1.11");
        }
        Phone::ben().invite(&mut world, "000");
        world.got_one(BEN_AT, "100");
        let SignalEvent::Called { from, .. } = world.event() else {
            panic!("no call");
        };
        let ben = DeviceId::parse(BEN).unwrap();
        assert_eq!(from, types::Caller::Device(ben));
    });
    let lines = lines.lock().unwrap();
    let mut lines = lines.iter().filter(|line| line.contains("not taken"));
    let line = lines.next().unwrap();
    for part in ["ERROR ", "the settings want that", "address=192.168.1.11 "] {
        assert!(line.contains(part), "no {part:?} in {line}");
    }
    assert_eq!(lines.next(), None);
}

#[test]
fn whoever_is_at_the_address_of_a_trunk_has_to_sign_in() {
    for (revision, has_phones, code) in [(1, true, "401"), (0, true, "401"), (0, false, "503")] {
        // The second one names a whole office, so nobody knows where the trunk is.
        for (network, may_call) in [("192.168.1.12", false), ("192.168.1.0/24", true)] {
            let mut site = Site::clone(&with_a_trunk(network));
            site.revision = revision;
            if !has_phones {
                site.extensions.clear();
            }
            let mut world = World::with(Arc::new(site));
            let before = counts(&world);
            stranger(BEN_AT).invite(&mut world, "000");
            if may_call {
                is_called(&mut world, BEN_AT);
                continue;
            }
            let no = world.got_one(BEN_AT, code);
            assert!(no.all("Retry-After").is_empty());
            world.no_event();
            assert_eq!(counts(&world), before);
        }
    }
}

#[test]
fn one_address_takes_nothing_from_the_others() {
    let mut world = World::new();
    let mut flood = stranger("192.168.1.20:5060");
    for n in 0..50 {
        flood.invite(&mut world, "000");
        let is_taken = n < limits::DIALS_PER_SECOND_OF_STRANGER;
        world.got_one(&flood.at, if is_taken { "100" } else { "503" });
    }
    assert_eq!(counts_in_vain(&mut world), (1, 1));
    let mut other = stranger("192.168.1.21:5060");
    other.invite(&mut world, "000");
    is_called(&mut world, &other.at);
    Phone::ben().invite(&mut world, "000");
    world.got_one(BEN_AT, "100");
    assert!(matches!(world.event(), SignalEvent::Called { .. }));
}

/// More than the exchange has places for, so that it can choose.
#[test]
fn so_many_calls_of_strangers_get_through() {
    for (mut world, most) in [
        (world((true, true)), limits::STRANGER_LEGS),
        (what_is_left(), limits::STRANGER_LEGS),
        (world((false, false)), limits::STRANGER_LEGS_WITHOUT_LIST),
    ] {
        let mut all = 0;
        for n in 1..=30 {
            let mut phone = stranger(&format!("192.168.7.{n}:5060"));
            let mut own = 0;
            for _ in 0..3 {
                // Not more often than anybody may dial.
                world.wait(0.5);
                world.packets.clear();
                world.events.clear();
                phone.invite(&mut world, "000");
                let first = world.events.front();
                let is_taken = matches!(first, Some(SignalEvent::Called { .. }));
                world.got_one(&phone.at, if is_taken { "100" } else { "503" });
                own += usize::from(is_taken);
            }
            assert!(own <= limits::LEGS_PER_STRANGER, "{own}");
            all += own;
        }
        assert_eq!(all, most);
    }
}

/// However many addresses there are, what the exchange hears stays short.
#[test]
fn a_hundred_strangers_whom_the_setting_refuses_are_21_and_a_number() {
    let mut world = world(CLOSED);
    for n in 1..=100 {
        let mut phone = stranger(&format!("192.168.7.{n}:5060"));
        phone.invite(&mut world, "000");
        assert!(!is_stale(&world.got_one(&phone.at, "401")));
    }
    assert_eq!(counts_in_vain(&mut world), (21, 21));
    world.wait(1.0);
    assert_eq!(counts_in_vain(&mut world), (79, 1));
    world.wait(10.0);
    world.no_event();
}
