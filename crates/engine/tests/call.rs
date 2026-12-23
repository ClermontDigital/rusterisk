//! Calls between two phones through the whole program, with real packets.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod support;

use std::{
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

use rustix::process::Signal;
use types::{DeviceId, Secret, SipDigest};

use crate::support::{
    HERE, Running, Site,
    phone::{Dialog, Phone},
};

const PHONES: [(&str, &str, &str); 2] = [
    ("101", "d0000000000000101", "example-101"),
    ("102", "d0000000000000102", "example-102"),
];

fn site() -> Site {
    let extensions = PHONES.map(|(number, id, password)| {
        let password = Secret::parse(password).unwrap();
        let digest = SipDigest::new(&DeviceId::parse(id).unwrap(), &password);
        format!(
            r#"{{"number": "{number}", "name": "{number}", "mailbox": null, "devices": [{{
                "id": "{id}", "kind": "Desk", "digest": "{}", "connection_key": null,
                "can_wake": false, "may_listen": false}}]}}"#,
            digest.expose()
        )
    });
    Site::new(&format!(
        r#"{{"format": 1, "database": "5f0c6d1e2b3a49788796a5b4c3d2e1f0", "revision": 1,
            "zone": "Australia/Brisbane", "trunks": [], "emergency": [],
            "extensions": [{}]}}"#,
        extensions.join(",")
    ))
}

fn phones(site: &Site) -> [Phone; 2] {
    let engine = SocketAddr::from((HERE, site.phone_port));
    PHONES.map(|(number, id, password)| {
        let mut phone = Phone::new(number, id, password, engine);
        phone.sign_in();
        phone
    })
}

/// A call that both have answered.
struct Call {
    caller: Dialog,
    other: Dialog,
    /// The engine's ports for the sound of each.
    to_caller: SocketAddr,
    to_other: SocketAddr,
    /// From the signed INVITE to the one that the other phone gets, and to the 180.
    invite: Duration,
    ringing: Duration,
}

fn connect(caller: &mut Phone, other: &mut Phone) -> Call {
    let mut dialog = caller.call(other.number);
    let sent = Instant::now();
    let invited = other.expect("INVITE ");
    let invite = sent.elapsed();
    let (other_dialog, to) = other.called(&invited);
    other.answer(&invited, "180 Ringing", &to, "");
    caller.expect("SIP/2.0 180");
    let ringing = sent.elapsed();
    other.answer(&invited, "200 OK", &to, &other.sdp());
    let answer = caller.expect("SIP/2.0 200");
    caller.confirm(&mut dialog, &answer);
    other.expect("ACK ");
    Call {
        caller: dialog,
        other: other_dialog,
        to_caller: answer.sound(),
        to_other: invited.sound(),
        invite,
        ringing,
    }
}

/// 20 ms of G.711 A, with its number as the sound, so that nobody can confuse two packets.
fn rtp(n: u16) -> Vec<u8> {
    let mut packet = vec![0x80, 8];
    packet.extend(n.to_be_bytes());
    packet.extend((u32::from(n) * 160).to_be_bytes());
    packet.extend([0, 0, 0, 7]);
    packet.extend(n.to_be_bytes().repeat(80));
    packet
}

/// One packet from one phone to the other, and how long it took.
fn say(n: u16, from: (&UdpSocket, SocketAddr), to: (&UdpSocket, SocketAddr)) -> Duration {
    let packet = rtp(n);
    let sent = Instant::now();
    from.0.send_to(&packet, from.1).unwrap();
    let mut heard = [0; 2000];
    let (length, by) = to.0.recv_from(&mut heard).unwrap();
    let time = sent.elapsed();
    // The header is the engine's own, and the sound is what was said.
    assert_eq!((heard[0], heard[1] & 0x7f, length), (0x80, 8, packet.len()));
    assert_eq!(heard[12..length], packet[12..]);
    // A phone behind a router hears only what comes from where it sends to.
    assert_eq!(by, to.1);
    time
}

fn talk(call: &Call, caller: &Phone, other: &Phone) -> Vec<Duration> {
    let (caller, other) = (
        (&caller.sound, call.to_caller),
        (&other.sound, call.to_other),
    );
    let times = (0..50).flat_map(|n| [say(n, caller, other), say(n, other, caller)]);
    times.collect()
}

#[test]
fn two_phones_call_each_other_talk_and_hang_up() {
    let site = site();
    let running = Running::start(&site);
    let [mut first, mut second] = phones(&site);
    // There are ports for two legs only, so each call has to give back what it took.
    for round in 0..8 {
        let (caller, other) = if round % 2 == 0 {
            (&mut first, &mut second)
        } else {
            (&mut second, &mut first)
        };
        let mut call = connect(caller, other);
        talk(&call, caller, other);
        if round % 4 < 2 {
            caller.hang_up(&mut call.caller);
            other.is_hung_up();
        } else {
            other.hang_up(&mut call.other);
            caller.is_hung_up();
        }
    }
    first.hears_nothing();
    second.hears_nothing();
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    assert!(!said.contains("ERROR") && !said.contains("WARN"), "{said}");
}

/// Phones that are not told would keep a silent call until they notice it by themselves.
#[test]
fn phones_hear_that_their_call_ends_when_the_engine_stops() {
    let site = site();
    let running = Running::start(&site);
    let [mut caller, mut other] = phones(&site);
    let call = connect(&mut caller, &mut other);
    talk(&call, &caller, &other);
    let stop = std::thread::spawn(move || running.stop(Signal::TERM));
    caller.is_hung_up();
    other.is_hung_up();
    let (is_well, said) = stop.join().unwrap();
    assert!(is_well, "{said}");

    // The same while it still rings.
    let running = Running::start(&site);
    let [mut caller, mut other] = phones(&site);
    caller.call(other.number);
    let invited = other.expect("INVITE ");
    let (_, to) = other.called(&invited);
    other.answer(&invited, "180 Ringing", &to, "");
    caller.expect("SIP/2.0 180");
    let stop = std::thread::spawn(move || running.stop(Signal::TERM));
    let refused = caller.next();
    assert!(refused.start.starts_with("SIP/2.0 "), "{refused:?}");
    assert!(refused.start > "SIP/2.0 400".into(), "{refused:?}");
    let cancel = other.expect("CANCEL ");
    other.answer(&cancel, "200 OK", &to, "");
    other.answer(&invited, "487 Request Terminated", &to, "");
    other.expect("ACK ");
    let (is_well, said) = stop.join().unwrap();
    assert!(is_well, "{said}");
}

/// Not a test. `cargo test --release --test call -- --ignored --nocapture` prints how long things
/// take on this machine.
#[test]
#[ignore = "measures"]
fn how_long_it_takes() {
    let site = site();
    let running = Running::start(&site);
    let before = running.memory();
    let [mut caller, mut other] = phones(&site);
    let (mut invites, mut ringings, mut packets) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..50 {
        let mut call = connect(&mut caller, &mut other);
        invites.push(call.invite);
        ringings.push(call.ringing);
        packets.append(&mut talk(&call, &caller, &other));
        caller.hang_up(&mut call.caller);
        other.is_hung_up();
    }
    for (what, mut times) in [
        ("signed INVITE to INVITE at the other phone", invites),
        ("signed INVITE to 180 at the caller", ringings),
        ("sound from phone to phone", packets),
    ] {
        times.sort();
        let [median, most, longest] =
            [50, 99, 100].map(|percent| times[(times.len() - 1) * percent / 100]);
        println!("{what}: median {median:?}, 99 % {most:?}, longest {longest:?}");
    }
    // Only Linux says it like this.
    println!(
        "memory before any call: {before:?}, after 50 calls: {:?}",
        running.memory()
    );
}
