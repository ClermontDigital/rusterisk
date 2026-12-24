//! An office, and calls in it.

use std::{
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

use types::{DeviceId, Secret, SipDigest};

use super::{
    HERE, LONG, Site,
    phone::{Dialog, Phone, id_of, password_of},
};

pub fn site(numbers: &[String]) -> Site {
    let extensions = numbers.iter().map(|number| {
        let id = DeviceId::parse(&id_of(number)).unwrap();
        let digest = SipDigest::new(&id, &Secret::parse(&password_of(number)).unwrap());
        format!(
            r#"{{"id": "{number:0>32}", "number": "{number}", "name": "{number}",
                "takes_messages": false, "shows": null, "minutes_a_day": null, "seconds": 30,
                "then": null, "away": false, "devices": [{{
                "id": "{id}", "kind": "Desk", "digest": "{}", "connection_key": null,
                "can_wake": false, "office": null}}]}}"#,
            digest.expose()
        )
    });
    Site::new(&format!(
        r#"{{"format": 1, "database": "5f0c6d1e2b3a49788796a5b4c3d2e1f0", "revision": 1,
            "zone": "Australia/Brisbane", "trunks": [], "numbers": [], "emergency": [],
            "allowed": [], "groups": [], "schedules": [], "origins": [],
            "offices": [{{"id": 1, "name": "Office", "networks": [], "area_code": "07"}}],
            "extensions": [{}]}}"#,
        extensions.collect::<Vec<_>>().join(",")
    ))
}

pub fn small_site() -> Site {
    site(&["101".into(), "102".into()])
}

pub fn phone(site: &Site, number: &str) -> Phone {
    assert!(!site.never_dials, "this test has said that it never dials");
    let mut phone = Phone::new(number, (HERE, site.phone_port()).into());
    phone.sign_in();
    phone
}

pub fn phones(site: &Site) -> [Phone; 2] {
    ["101", "102"].map(|number| phone(site, number))
}

/// A call that both have answered.
pub struct Call {
    pub caller: Dialog,
    pub other: Dialog,
    /// The engine's ports for the sound of each.
    pub to_caller: SocketAddr,
    pub to_other: SocketAddr,
    /// From the signed INVITE to the one that the other phone gets, and to the 180.
    pub invite: Duration,
    pub ringing: Duration,
}

pub fn connect(caller: &mut Phone, other: &mut Phone) -> Call {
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

/// What a caller says until somebody hears it.
const HELLO: u16 = u16::MAX;

/// The engine may join the two a moment after both have answered. What is said before is lost.
fn begin(from: (&UdpSocket, SocketAddr), to: (&UdpSocket, SocketAddr)) {
    let start = Instant::now();
    to.0.set_read_timeout(Some(LONG / 200)).unwrap();
    // Each time as another speaker, or it would count as the same packet again.
    for speaker in 100_u32.. {
        let mut packet = rtp(HELLO);
        packet[8..12].copy_from_slice(&speaker.to_be_bytes());
        from.0.send_to(&packet, from.1).unwrap();
        if to.0.recv_from(&mut [0; 2000]).is_ok() {
            break;
        }
        assert!(start.elapsed() < LONG, "nobody hears the caller");
    }
    to.0.set_read_timeout(Some(LONG)).unwrap();
}

/// 20 ms of G.711 A, with its number as the sound, so that nobody can confuse two packets.
pub fn rtp(n: u16) -> Vec<u8> {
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
    let (length, by) = loop {
        let (length, by) = to.0.recv_from(&mut heard).unwrap();
        if heard[12..14] != HELLO.to_be_bytes() {
            break (length, by);
        }
    };
    let time = sent.elapsed();
    // The header is the engine's own, and the sound is what was said.
    assert_eq!((heard[0], heard[1] & 0x7f, length), (0x80, 8, packet.len()));
    assert_eq!(heard[12..length], packet[12..]);
    // A phone behind a router hears only what comes from where it sends to.
    assert_eq!(by, to.1);
    time
}

pub fn talk(call: &Call, caller: &Phone, other: &Phone) -> Vec<Duration> {
    let (caller, other) = (
        (&caller.sound, call.to_caller),
        (&other.sound, call.to_other),
    );
    begin(caller, other);
    let times = (0..50).flat_map(|n| [say(n, caller, other), say(n, other, caller)]);
    times.collect()
}
