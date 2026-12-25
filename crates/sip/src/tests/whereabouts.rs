//! Where the server of a line is, and who is heard from there.

use std::net::SocketAddr;

use link::Trunk;
use types::TrunkId;

use super::{
    lines::{
        PROVIDER, beginnings, call_out, changes, dropped, help, is_refused_at_once, line, mobile,
        says, talks, urgent, world,
    },
    *,
};
use crate::LineAt;

/// Another machine in the networks of the line, one that is not in them, and one of ours.
const SECOND: &str = "1/203.0.113.11:5060";
const OUTSIDE: &str = "1/192.0.2.10:5060";

fn by_name() -> Trunk {
    Trunk {
        server: "sip.example.invalid".into(),
        ..line()
    }
}

fn addresses(at: &[&str]) -> Vec<SocketAddr> {
    let address = |at: &&str| path(at).remote().unwrap();
    at.iter().map(address).collect()
}

/// The name leads there now.
fn is_at(world: &mut World, at: &[&str]) {
    let now = world.moment();
    let line = &world.sip.site.trunks[0];
    let found = LineAt {
        line: line.id,
        server: line.server.clone(),
        port: line.port,
        addresses: addresses(at),
    };
    world.sip.line_is_at(now, &found);
}

/// Nothing has come from there for a while, or something has.
fn is_silent(world: &mut World, at: &str) {
    let (now, at) = (world.now, addresses(&[at])[0]);
    world.sip.places.is_silent(now, TrunkId(1), at);
}

fn has_replied(world: &mut World, at: &str) {
    let (now, at) = (world.now, addresses(&[at])[0]);
    world.sip.places.has_replied(now, TrunkId(1), at);
}

/// A call for help and another one go there. `None`: they are refused at once.
#[track_caller]
fn both_go(world: &mut World, at: [Option<&str>; 2]) {
    let n = world.sip.next() + 1000;
    let calls = [(urgent(n), help("000")), (leg(n), mobile())];
    for ((leg, called), at) in calls.into_iter().zip(at) {
        call_out(world, leg, 1, called);
        let Some(at) = at else {
            is_refused_at_once(world, leg);
            continue;
        };
        let invite = world.got_one(at, "INVITE");
        world.send(at, &invite.reply("486 Busy Here", "p", ""));
        world.got_one(at, "ACK");
        assert!(matches!(world.event(), SignalEvent::Refused { .. }));
        world.wait(60.0);
        world.no_leg_is_left();
    }
}

#[test]
fn a_name_is_called_at_its_address() {
    let mut world = world(vec![by_name()]);
    both_go(&mut world, [None; 2]);
    let lines = Lines::default();
    with_log(&lines, || {
        is_at(&mut world, &[]);
        is_at(&mut world, &[PROVIDER, SECOND]);
        is_at(&mut world, &[PROVIDER, SECOND]);
    });
    let said = lines.lock().unwrap().join("");
    assert_eq!(said.matches("it is known now where").count(), 1, "{said}");
    call_out(&mut world, leg(1), 1, mobile());
    let invite = world.got_one(PROVIDER, "INVITE");
    // The provider reads its name and not the address.
    let start = "INVITE sip:0491570156@sip.example.invalid SIP/2.0";
    assert_eq!(invite.start(), start);
    assert_eq!(invite.header("To"), "<sip:0491570156@sip.example.invalid>");
    world.end(leg(1), Cause::HungUp);

    // On the port that the answer says.
    let mut world = self::world(vec![by_name()]);
    let elsewhere = "1/203.0.113.10:5070";
    is_at(&mut world, &[elsewhere]);
    both_go(&mut world, [Some(elsewhere); 2]);
}

#[test]
fn the_next_address_has_its_turn_when_one_is_silent() {
    let mut world = world(vec![by_name()]);
    let third = "1/203.0.113.12:5060";
    is_at(&mut world, &[PROVIDER, SECOND, third]);
    both_go(&mut world, [Some(PROVIDER); 2]);
    is_silent(&mut world, PROVIDER);
    both_go(&mut world, [Some(SECOND); 2]);
    has_replied(&mut world, SECOND);
    // It stays, whatever the name says after that.
    is_at(&mut world, &[third, PROVIDER]);
    has_replied(&mut world, PROVIDER);
    both_go(&mut world, [Some(SECOND); 2]);
}

/// Whoever can answer for the name server could send all calls somewhere else.
#[test]
fn an_answer_with_only_a_stranger_moves_no_call() {
    let mut world = world(vec![by_name()]);
    is_at(&mut world, &[PROVIDER]);
    is_at(&mut world, &[OUTSIDE]);
    both_go(&mut world, [Some(PROVIDER); 2]);
    // Nor after a restart, while no name server answers.
    let kept = world.sip.lines_at();
    let mut world = self::world(vec![by_name()]);
    let now = world.moment();
    world.sip.restore_lines(now, &kept);
    both_go(&mut world, [Some(PROVIDER); 2]);
    // Only a call for help goes there, once the other one is silent.
    is_at(&mut world, &[OUTSIDE]);
    is_silent(&mut world, PROVIDER);
    both_go(&mut world, [Some(OUTSIDE), Some(PROVIDER)]);
}

#[test]
fn a_new_site_does_not_forget_where_a_line_is() {
    let mut world = world(vec![by_name()]);
    is_at(&mut world, &[PROVIDER]);
    changes(&mut world, vec![by_name()]);
    both_go(&mut world, [Some(PROVIDER); 2]);
    world.send(PROVIDER, &beginnings()[3]);
    world.got_one(PROVIDER, "200");
    let other = Trunk {
        server: "sip.other.invalid".into(),
        ..by_name()
    };
    changes(&mut world, vec![other]);
    both_go(&mut world, [None; 2]);
}

/// Also if the site names its address: then nobody else can be meant.
#[test]
fn a_server_outside_of_its_networks_is_heard_only_in_a_call_for_help() {
    let written = Trunk {
        server: "192.0.2.10".into(),
        ..line()
    };
    for (line, is_by_name) in [(written, false), (by_name(), true)] {
        let mut world = world(vec![line]);
        if is_by_name {
            is_at(&mut world, &[OUTSIDE]);
        }
        call_out(&mut world, leg(1), 1, mobile());
        is_refused_at_once(&mut world, leg(1));
        for message in beginnings() {
            world.send(OUTSIDE, &message);
            world.nothing_went_out();
        }
        world.no_event();

        call_out(&mut world, urgent(1), 1, help("000"));
        let invite = world.got_one(OUTSIDE, "INVITE");
        let ok = invite.reply("200 OK", "p", ANSWER);
        // A neighbour of it is not heard.
        let beside = "1/192.0.2.11:5060";
        world.send(beside, &ok);
        world.no_event();
        assert_eq!(dropped(&world, beside), 1);
        world.send(OUTSIDE, &ok);
        let ack = world.got_one(OUTSIDE, "ACK");
        assert!(matches!(world.event(), SignalEvent::Answered { .. }));
        for message in beginnings() {
            world.send(OUTSIDE, &message);
            world.nothing_went_out();
        }
        world.send(OUTSIDE, &says(&ack, 1, "BYE", ""));
        world.got_one(OUTSIDE, "200");
        assert_eq!(world.event(), gone(urgent(1), Gone::HungUp));
        assert_eq!(dropped(&world, OUTSIDE), 0);
    }
}

/// The one who names it sends our own messages back to us otherwise.
#[test]
fn no_line_is_at_an_address_of_this_machine() {
    let mut world = world(vec![line()]);
    both_go(&mut world, [Some(PROVIDER); 2]);
    let ours = path(PROVIDER).remote().unwrap().ip();
    world.sip.machine([ours]);
    both_go(&mut world, [None; 2]);
    world.sip.machine([]);
    both_go(&mut world, [Some(PROVIDER); 2]);
    world.is_reached_at(Some(ours));
    both_go(&mut world, [None; 2]);
}

/// The site changes while a call is up, or the name leads somewhere else. The call has to end all
/// the same, and nobody begins another one there.
#[test]
fn a_call_ends_where_it_was_whatever_becomes_of_its_line() {
    type Change = fn(&mut World);
    let events: [Change; 4] = [
        |world| changes(world, Vec::new()),
        |world| {
            let networks = vec!["198.51.100.0/28".parse().unwrap()];
            let server = "198.51.100.1".into();
            let other = Trunk {
                networks,
                server,
                ..by_name()
            };
            changes(world, vec![other]);
        },
        |world| {
            let other = Trunk {
                our_port: 5070,
                ..by_name()
            };
            changes(world, vec![other]);
        },
        |world| {
            is_at(world, &[SECOND]);
            is_silent(world, PROVIDER);
            has_replied(world, SECOND);
        },
    ];
    for (n, change) in events.into_iter().enumerate() {
        let mut world = world(vec![by_name()]);
        is_at(&mut world, &[PROVIDER]);
        let ack = talks(&mut world);
        change(&mut world);
        world.send(PROVIDER, &says(&ack, 1, "OPTIONS", ""));
        world.got_one(PROVIDER, "200");
        world.end(leg(1), Cause::HungUp);
        let bye = world.got_one(PROVIDER, "BYE");
        world.send(PROVIDER, &bye.reply("200 OK", "", ""));
        // It was heard, so it does not go out again.
        world.wait(60.0);
        world.nothing_went_out();
        world.no_event();
        world.no_leg_is_left();
        // The last one is still a line, and the others are shut.
        world.send(PROVIDER, &beginnings()[1]);
        match n {
            3 => _ = world.got_one(PROVIDER, "480"),
            _ => assert_eq!(dropped(&world, PROVIDER), 1),
        }
        world.nothing_went_out();
    }
}
