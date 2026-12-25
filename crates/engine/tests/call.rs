//! Calls between two phones through the whole program, with real packets.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
#![allow(clippy::disallowed_methods)]

mod support;

use std::time::{Duration, Instant};

use rustix::process::Signal;

use crate::support::{
    Running,
    calls::{connect, phone, phones, rtp, site, small_site, talk},
};

#[test]
fn two_phones_call_each_other_talk_and_hang_up() {
    let site = small_site();
    let running = Running::start(&site);
    let [mut first, mut second] = phones(&site);
    let start = Instant::now();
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
        caller.hears_goodbye();
        other.hears_goodbye();
    }
    // It takes far less, also on a busy machine, unless one thread waits for another until it looks
    // by itself.
    let time = start.elapsed();
    assert!(time < Duration::from_secs(3), "{time:?}");
    first.hears_nothing();
    second.hears_nothing();
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    // It says that it has settings that are only for tests, and that is all. With the feature
    // `faults` it also warns of itself.
    let warnings = 1 + usize::from(cfg!(feature = "faults"));
    assert_eq!(said.matches(" WARN ").count(), warnings, "{said}");
    assert!(!said.contains("ERROR"), "{said}");
    // Nor whom anyone has called.
    assert!(!said.contains("Dialled"), "{said}");
}

/// The engine believes that only of a local network. Other systems do not have this address.
#[test]
#[cfg(target_os = "linux")]
fn a_phone_can_have_its_sound_at_another_local_address() {
    let site = small_site();
    let running = Running::start(&site);
    let [mut caller, mut other] = phones(&site);
    caller.has_sound_at("127.0.0.2".parse().unwrap());
    let call = connect(&mut caller, &mut other);
    talk(&call, &caller, &other);
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
}

/// As when a container is paused, or a whole machine. The engine looks after its threads, and must
/// not take this for a thread that hangs.
#[test]
fn a_pause_ends_no_call() {
    let site = small_site();
    let running = Running::start(&site);
    let [mut caller, mut other] = phones(&site);
    let mut call = connect(&mut caller, &mut other);
    running.signal(Signal::STOP);
    std::thread::sleep(Duration::from_secs(7));
    running.signal(Signal::CONT);
    talk(&call, &caller, &other);
    // Time for more looks than one.
    std::thread::sleep(Duration::from_secs(2));
    caller.hang_up(&mut call.caller);
    other.is_hung_up();
    let (is_well, said) = running.stop(Signal::TERM);
    assert!(is_well, "{said}");
    assert!(!said.contains("ERROR"), "{said}");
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
    // One phone alone would soon have to wait, because it may begin only so much in a second.
    // None of them is an emergency number, as 106 would be.
    let numbers: Vec<_> = (201..=220).map(|n| n.to_string()).collect();
    let site = site(&numbers);
    let running = Running::start(&site);
    let before = running.memory();
    let mut phones: Vec<_> = numbers.iter().map(|n| phone(&site, n)).collect();
    let (mut invites, mut ringings, mut packets) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..5 {
        for pair in phones.chunks_mut(2) {
            let [caller, other] = pair else {
                unreachable!()
            };
            let mut call = connect(caller, other);
            invites.push(call.invite);
            ringings.push(call.ringing);
            packets.append(&mut talk(&call, caller, other));
            caller.hang_up(&mut call.caller);
            other.is_hung_up();
        }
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
    site.sound_ports = "11000-11519".into();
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
