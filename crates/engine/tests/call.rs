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
    phone::{Dialog, Phone, id_of, password_of},
};

fn site(numbers: &[String]) -> Site {
    let extensions = numbers.iter().map(|number| {
        let id = DeviceId::parse(&id_of(number)).unwrap();
        let digest = SipDigest::new(&id, &Secret::parse(&password_of(number)).unwrap());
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
        extensions.collect::<Vec<_>>().join(",")
    ))
}

fn small_site() -> Site {
    site(&["101".into(), "102".into()])
}

fn phone(site: &Site, number: &str) -> Phone {
    let mut phone = Phone::new(number, (HERE, site.phone_port).into());
    phone.sign_in();
    phone
}

fn phones(site: &Site) -> [Phone; 2] {
    ["101", "102"].map(|number| phone(site, number))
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
    let mut dialog = caller.call(&other.number);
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
    let site = small_site();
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
    let site = small_site();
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
    caller.call(&other.number);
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
    let site = small_site();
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

/// Not a test either: 100 calls at once, for 10 seconds.
#[test]
#[ignore = "measures"]
fn how_much_100_calls_need() {
    const CALLS: usize = 100;
    const PACKETS: u16 = 500;
    let numbers: Vec<_> = (1000..1000 + 2 * CALLS).map(|n| n.to_string()).collect();
    let mut site = site(&numbers);
    site.sound_ports = "30000-30519".into();
    let running = Running::start(&site);
    let mut phones: Vec<_> = numbers.iter().map(|n| phone(&site, n)).collect();
    let signed_in = running.memory();
    let mut ways = Vec::new();
    for pair in phones.chunks_mut(2) {
        let [caller, other] = pair else {
            unreachable!()
        };
        let call = connect(caller, other);
        ways.push((caller.sound.try_clone().unwrap(), call.to_caller));
        ways.push((other.sound.try_clone().unwrap(), call.to_other));
    }
    let start = Instant::now();
    let work = running.work();
    let speakers: Vec<_> = ways
        .iter()
        .map(|(s, to)| (s.try_clone().unwrap(), *to))
        .collect();
    let speak = std::thread::spawn(move || {
        for n in 0..PACKETS {
            for (socket, to) in &speakers {
                let mut packet = rtp(n);
                let now = u64::try_from(start.elapsed().as_nanos()).unwrap();
                packet[12..20].copy_from_slice(&now.to_be_bytes());
                socket.send_to(&packet, to).unwrap();
            }
            let next = Duration::from_millis(20) * u32::from(n + 1);
            std::thread::sleep(next.saturating_sub(start.elapsed()));
        }
    });
    let mut times = Vec::new();
    for (socket, _) in &ways {
        socket.set_nonblocking(true).unwrap();
    }
    let mut packet = [0; 200];
    let mut end = None;
    while end.is_none_or(|end| Instant::now() < end) {
        for (socket, _) in &ways {
            while let Ok((length, _)) = socket.recv_from(&mut packet) {
                // A report (RTCP) for the phone whose port is the one before.
                if length != 172 {
                    continue;
                }
                let sent = u64::from_be_bytes(packet[12..20].try_into().unwrap());
                times.push(start.elapsed() - Duration::from_nanos(sent));
            }
        }
        if end.is_none() && speak.is_finished() {
            end = Some(Instant::now() + Duration::from_millis(200));
        }
    }
    let time = start.elapsed();
    let sent = ways.len() * usize::from(PACKETS);
    times.sort();
    let [median, most, longest] =
        [50, 99, 100].map(|percent| times[(times.len() - 1) * percent / 100]);
    println!("sound: median {median:?}, 99 % {most:?}, longest {longest:?}");
    println!("packets: {sent} sent, {} heard", times.len());
    println!(
        "memory: {signed_in:?} with 200 phones, {:?} with 100 calls",
        running.memory()
    );
    if let (Some(before), Some(after)) = (work, running.work()) {
        println!(
            "work: {:.1} % of one core",
            100.0 * (after - before).as_secs_f64() / time.as_secs_f64()
        );
    }
}
