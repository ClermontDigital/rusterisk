//! At which addresses there is somebody whom we know. `World` looks at that after every step of
//! every other test too.

use super::*;

const SERVER: &str = "sip:192.168.1.2";
const OTHER: &str = "192.168.1.77:5060";
const LEAVES: &str = "Contact: *\r\nExpires: 0\r\n";

fn ip(at: &str) -> IpAddr {
    path(at).remote().unwrap().ip()
}

/// Whether Anna, Ben and somebody else are known where they are.
fn known(world: &World) -> [bool; 3] {
    [ANNA_AT, BEN_AT, OTHER].map(|at| world.sip.knows(ip(at)))
}

fn leaves(world: &mut World, phone: &mut Phone) {
    let to = format!("<sip:{}@192.168.1.2>", phone.id);
    phone.signed(world, "REGISTER", SERVER, &to, LEAVES);
    let at = phone.at.clone();
    world.got_one(&at, "200");
    assert!(matches!(world.event(), SignalEvent::Unregistered { .. }));
}

/// With a new challenge, because each is good for one address.
fn moves(world: &mut World, phone: &mut Phone, at: &str) {
    phone.at = at.into();
    phone.nonce.clear();
    phone.register(world);
}

#[test]
fn a_phone_is_known_where_it_is_signed_in() {
    let mut world = World::new();
    let mut anna = Phone::anna();
    let to = format!("<sip:{ANNA}@192.168.1.2>");
    let asks = anna.request("REGISTER", SERVER, &to, "");
    world.send(ANNA_AT, &asks);
    world.got_one(ANNA_AT, "401");
    assert_eq!(known(&world), [false; 3]);

    anna.register(&mut world);
    assert_eq!(known(&world), [true, false, false]);
    // The same address in its other form.
    assert!(world.sip.knows("::ffff:192.168.1.11".parse().unwrap()));
    // It signs in again, and is still one phone.
    anna.register(&mut world);
    leaves(&mut world, &mut anna);
    assert_eq!(known(&world), [false; 3]);

    anna.register(&mut world);
    moves(&mut world, &mut anna, OTHER);
    assert_eq!(known(&world), [false, false, true]);
    // The site does not have it any more.
    let site = site(&[(BEN, "ben's")]);
    world.act(|sip, now, out| sip.site(now, site, out));
    assert_eq!(known(&world), [false; 3]);
}

#[test]
fn a_phone_whose_time_is_over_is_not_known() {
    let mut world = World::new();
    Phone::ben().register(&mut world);
    world.wait(3700.0);
    assert!(matches!(world.event(), SignalEvent::Unregistered { .. }));
    assert_eq!(known(&world), [false; 3]);
}

#[test]
fn an_address_is_known_until_the_last_phone_there_has_left() {
    let mut world = World::new();
    let (mut anna, mut ben) = (Phone::anna(), Phone::ben());
    ben.at = "192.168.1.11:5070".into();
    anna.register(&mut world);
    ben.register(&mut world);
    leaves(&mut world, &mut anna);
    assert_eq!(known(&world), [true, false, false]);
    leaves(&mut world, &mut ben);
    assert_eq!(known(&world), [false; 3]);
}

#[test]
fn whoever_is_in_a_call_is_known() {
    let mut world = World::new();
    // A phone can call without being signed in.
    let caller = Caller::calls(&mut world, "000");
    assert_eq!(known(&world), [true, false, false]);

    // One that we have called is known for as long as that call is open, signed in or not.
    let mut ben = Phone::ben();
    let contact = ben.register(&mut world);
    call_ben(&mut world, contact);
    leaves(&mut world, &mut ben);
    assert_eq!(known(&world), [true, true, false]);

    world.end(leg(1), Cause::HungUp);
    world.got_one(BEN_AT, "CANCEL");
    assert_eq!(known(&world), [true, false, false]);
    world.end(caller.leg, Cause::NoTrunk);
    world.got_one(ANNA_AT, "503");
    assert_eq!(known(&world), [false; 3]);
}

fn call_ben(world: &mut World, contact: ContactId) {
    call(world, leg(1), contact);
    let invite = world.got_one(BEN_AT, "INVITE");
    world.send(BEN_AT, &invite.reply("180 Ringing", "ben", ""));
    assert!(matches!(world.event(), SignalEvent::Rings { .. }));
}

#[test]
fn a_call_is_known_where_its_phone_goes() {
    let mut world = World::new();
    let (caller, _) = Caller::talks(&mut world);
    let mut anna = caller.phone;
    assert_eq!(known(&world), [true, false, false]);
    anna.register(&mut world);
    moves(&mut world, &mut anna, OTHER);
    assert_eq!(known(&world), [false, false, true]);
    // Now only the call is there.
    leaves(&mut world, &mut anna);
    assert_eq!(known(&world), [false, false, true]);
    world.end(caller.leg, Cause::HungUp);
    world.got_one(OTHER, "BYE");
    assert_eq!(known(&world), [false; 3]);
}

/// Where nobody is any more since the last time.
fn left(world: &mut World) -> Vec<IpAddr> {
    std::mem::take(&mut world.gone)
}

/// What goes out in the step that ends it is still for somebody whom we knew.
#[test]
fn an_address_is_gone_once_when_its_call_ends() {
    let mut world = World::new();
    let caller = Caller::calls(&mut world, "000");
    assert!(left(&mut world).is_empty());
    world.end(caller.leg, Cause::NoTrunk);
    world.got_one(ANNA_AT, "503");
    assert_eq!(left(&mut world), [ip(ANNA_AT)]);
    // It has not heard that.
    world.send(ANNA_AT, &caller.invite);
    world.got_one(ANNA_AT, "503");
    assert!(left(&mut world).is_empty());
}

#[test]
fn an_address_is_gone_with_the_last_one_there() {
    let mut world = World::new();
    let (mut anna, mut ben) = (Phone::anna(), Phone::ben());
    ben.at = "192.168.1.11:5070".into();
    anna.register(&mut world);
    ben.register(&mut world);
    leaves(&mut world, &mut anna);
    assert!(left(&mut world).is_empty());
    leaves(&mut world, &mut ben);
    assert_eq!(left(&mut world), [ip(ANNA_AT)]);

    anna.register(&mut world);
    moves(&mut world, &mut anna, OTHER);
    assert_eq!(left(&mut world), [ip(ANNA_AT)]);
    // The site does not have it any more.
    let site = site(&[(BEN, "ben's")]);
    world.act(|sip, now, out| sip.site(now, site, out));
    assert_eq!(left(&mut world), [ip(OTHER)]);
}

#[test]
fn an_address_is_not_gone_while_a_phone_or_a_call_is_there() {
    let mut world = World::new();
    let mut ben = Phone::ben();
    let contact = ben.register(&mut world);
    call_ben(&mut world, contact);
    leaves(&mut world, &mut ben);
    assert!(left(&mut world).is_empty());
    ben.register(&mut world);
    world.end(leg(1), Cause::HungUp);
    world.got_one(BEN_AT, "CANCEL");
    assert!(left(&mut world).is_empty());
    leaves(&mut world, &mut ben);
    assert_eq!(left(&mut world), [ip(BEN_AT)]);
}

/// Whoever sends the packets lets others go first.
#[test]
fn what_asks_a_phone_whether_it_is_there_begins_with_its_method() {
    let mut world = World::new();
    world.phones_say_yes = false;
    let (leg, _) = talk_to_ben(&mut world, 1);
    // The first one comes within a minute, and the call has none of its own until somebody asks.
    world.wait(65.0);
    let mut questions = world.got(BEN_AT);
    assert!(!questions.is_empty());
    world.order(SignalOrder::Ask { leg });
    let in_call = world.got(BEN_AT);
    assert!(in_call.iter().any(|got| !got.is_question()));
    questions.extend(in_call);
    for got in questions {
        assert!(got.text.starts_with("OPTIONS "), "{}", got.text);
    }
}
